//! Dedicated-thread actor handle for the OCCT geometry kernel.
//!
//! OCCT uses process-global state (memory allocators, shape naming tables,
//! Standard_Failure exception state, STEP writer state), making concurrent
//! access undefined behaviour. `OcctKernelHandle` wraps communication with
//! a dedicated `std::thread` that owns the real `OcctKernel`, using
//! `tokio::sync::mpsc` / `oneshot` channels for request–reply messaging.
//! Every request is one boxed closure over the `OcctKernel`, run through
//! `call` (sync) or `call_async`; those two and the `job` builder they share
//! are the only places a channel send happens.
//!
//! The kernel thread is a plain `std::thread` (not a tokio task) because OCCT
//! operations are blocking CPU-bound FFI calls that would starve the async
//! runtime.
//!
//! `OcctKernelHandle` is naturally `Send + Sync` (channel senders are) and
//! implements `GeometryKernel`, so it can be used anywhere a boxed kernel
//! is expected.

use crate::{
    BooleanOpHistoryRecords, LocalFeatureOpHistoryRecords, LoftOpHistoryRecords, OcctKernel,
    SweepOpHistoryRecords,
};
use reify_ir::{AttributeHistory, ExportError, ExportFormat, ExportOptions, ExportWarning, GeometryError, GeometryHandle, GeometryHandleId, GeometryKernel, GeometryOp, GeometryQuery, Mesh, OpaqueState, QueryError, TessError, TessellatedBody, Value, WarmStartable, debug_assert_query_many_invariant};
use tokio::sync::{mpsc, oneshot};

/// The kernel thread is gone: its request channel closed or the reply was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelDied;

impl std::fmt::Display for ChannelDied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("kernel thread died")
    }
}

impl std::error::Error for ChannelDied {}

impl From<ChannelDied> for GeometryError {
    fn from(died: ChannelDied) -> Self {
        GeometryError::OperationFailed(died.to_string())
    }
}

impl From<ChannelDied> for QueryError {
    fn from(died: ChannelDied) -> Self {
        QueryError::QueryFailed(died.to_string())
    }
}

impl From<ChannelDied> for ExportError {
    fn from(died: ChannelDied) -> Self {
        ExportError::IoError(died.to_string())
    }
}

impl From<ChannelDied> for TessError {
    fn from(died: ChannelDied) -> Self {
        TessError::TessellationFailed(died.to_string())
    }
}

/// One request to the kernel thread: a closure it runs against its `OcctKernel`.
type Job = Box<dyn FnOnce(&mut OcctKernel) + Send>;

/// Box `f` as a [`Job`] that sends `f`'s result back on a fresh oneshot, and
/// return the job with the receiving end of that oneshot.
fn job<R: Send + 'static>(
    f: impl FnOnce(&mut OcctKernel) -> R + Send + 'static,
) -> (Job, oneshot::Receiver<R>) {
    let (reply, answer) = oneshot::channel();
    let request: Job = Box::new(move |kernel| {
        let _ = reply.send(f(kernel));
    });
    (request, answer)
}

/// Thread-safe handle to an OCCT kernel running on a dedicated thread.
///
/// All geometry operations are serialized through a channel to the kernel
/// thread. The handle is `Send + Sync` and implements `GeometryKernel`.
///
/// # Async safety
///
/// The sync methods (`execute`, `query`, `export`, `tessellate`) use
/// `blocking_send`/`blocking_recv` and **panic if called from an async
/// context**. Use the `_async` variants (`execute_async`, `query_async`,
/// `export_async`, `tessellate_async`) from async code.
///
/// The `WarmStartable` trait methods (`warm_state`, `with_warm_state`) are
/// the trait no-op, answered on the calling thread without touching the
/// channel, so they are safe from both sync and async contexts.
///
/// # Drop behaviour
///
/// When dropped inside an async context, the handle detaches the kernel
/// thread (it exits naturally when its channel closes) but does **not**
/// join it — avoiding blocking a tokio worker thread. For deterministic
/// cleanup from async code, call [`shutdown()`](Self::shutdown) instead.
/// When dropped outside an async context, the thread is joined normally.
pub struct OcctKernelHandle {
    tx: mpsc::Sender<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl OcctKernelHandle {
    /// Spawn a new OCCT kernel on a dedicated OS thread and return a handle.
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel::<Job>(32);

        let thread = std::thread::spawn(move || {
            let mut kernel = OcctKernel::new();
            while let Some(request) = rx.blocking_recv() {
                request(&mut kernel);
            }
            // Channel closed (sender dropped) → exit cleanly.
        });

        Self {
            tx,
            thread: Some(thread),
        }
    }

    /// Run `f` against the kernel on its thread and wait for its result.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context; use
    /// [`call_async`](Self::call_async) there.
    pub(crate) fn call<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut OcctKernel) -> R + Send + 'static,
    ) -> Result<R, ChannelDied> {
        let (request, answer) = job(f);
        self.tx.blocking_send(request).map_err(|_| ChannelDied)?;
        answer.blocking_recv().map_err(|_| ChannelDied)
    }

    /// Run `f` against the kernel on its thread and await its result.
    ///
    /// Safe to call from within a tokio async execution context.
    pub(crate) async fn call_async<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut OcctKernel) -> R + Send + 'static,
    ) -> Result<R, ChannelDied> {
        let (request, answer) = job(f);
        self.tx.send(request).await.map_err(|_| ChannelDied)?;
        answer.await.map_err(|_| ChannelDied)
    }

    /// Explicitly shut down the kernel thread from an async context.
    ///
    /// Drops the channel sender (closing the channel so the kernel thread exits
    /// naturally) then joins the kernel thread via `spawn_blocking` to avoid
    /// blocking the async worker.
    ///
    /// This gives async callers a deterministic cleanup path — the kernel
    /// thread has fully exited (and OCCT resources are freed) by the time
    /// this future resolves.
    pub async fn shutdown(mut self) {
        // Close the channel by replacing the sender with a dummy.
        let (dummy_tx, _) = mpsc::channel::<Job>(1);
        let _ = std::mem::replace(&mut self.tx, dummy_tx);

        if let Some(thread) = self.thread.take() {
            // Join on a blocking thread to avoid blocking the async worker.
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
        // self.thread is now None, so Drop will be a no-op.
    }
}

/// Run `f` where tokio's blocking primitives are allowed and return its value:
/// inline when no tokio runtime is current, otherwise on a scoped helper
/// `std::thread`, because those primitives panic on an async worker. A panic
/// in `f` propagates to the caller on either path.
fn off_async_worker<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    if tokio::runtime::Handle::try_current().is_err() {
        return f();
    }
    std::thread::scope(|scope| {
        scope
            .spawn(f)
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

impl Drop for OcctKernelHandle {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // Replace tx with a dummy sender, dropping the original. This closes
            // the channel, causing the kernel thread's recv loop to exit.
            let (dummy_tx, _) = mpsc::channel::<Job>(1);
            let _ = std::mem::replace(&mut self.tx, dummy_tx);

            // Detect whether we're inside an async execution context.
            if tokio::runtime::Handle::try_current().is_ok() {
                // Inside async context: do NOT call thread.join() — it would
                // block the tokio worker thread. The kernel thread will exit
                // naturally when its recv loop sees the closed channel.
                // OCCT resources are freed when the thread exits (just
                // asynchronously). For deterministic cleanup, use shutdown().
                //
                // FORWARD-LOOKING HAZARD (task 5212, harmless today): skipping
                // thread.join() here is safe ONLY because the OcctKernelHandle
                // session is never dropped-and-rebuilt inside the tokio runtime
                // today. If an 'open file' / session-swap flow is ever wired to
                // recreate this handle inside the async runtime, the old kernel
                // thread could still be draining while a new one spawns — two
                // OS threads mutating OCCT's process-global state concurrently
                // (UB). Such a flow must route teardown through shutdown()
                // (which joins via spawn_blocking) rather than relying on Drop.
            } else {
                // Outside async context: safe to block on join for
                // deterministic cleanup.
                let _ = thread.join();
            }
        }
    }
}

/// `OcctKernel::export` into a byte buffer, so the bytes can cross the channel.
fn export_bytes(
    kernel: &mut OcctKernel,
    handle: GeometryHandleId,
    format: ExportFormat,
) -> Result<Vec<u8>, ExportError> {
    let mut buf = Vec::new();
    kernel.export(handle, format, &mut buf).map(|()| buf)
}

impl OcctKernelHandle {
    /// Execute a geometry operation on the kernel thread.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`execute_async`](Self::execute_async) instead.
    pub fn execute(&self, op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
        let op = op.clone();
        self.call(move |kernel| kernel.execute(&op))?
    }

    /// Export a geometry handle to the given format, writing bytes to `writer`.
    ///
    /// The kernel thread serializes to a `Vec<u8>` internally, then sends the
    /// bytes back through the channel. The handle writes them to the caller's
    /// writer. This avoids sending the `!Send` `&mut dyn Write` across threads.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`export_async`](Self::export_async) instead.
    pub fn export(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        writer: &mut dyn std::io::Write,
    ) -> Result<(), ExportError> {
        let bytes = self.call(move |kernel| export_bytes(kernel, handle, format))??;
        writer
            .write_all(&bytes)
            .map_err(|e| ExportError::IoError(e.to_string()))
    }

    /// Export a geometry handle honoring [`ExportOptions`] (the STEP schema),
    /// writing bytes to `writer` and returning any non-fatal export warnings.
    ///
    /// The schema selection (and any AP242→AP214 fallback) happens on the
    /// kernel thread alongside the FFI. The kernel serializes to a `Vec<u8>`
    /// internally and replies with `(bytes, warnings)`; the handle writes the
    /// bytes to the caller's writer and returns the warnings.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn export_with_options(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        options: &ExportOptions,
        writer: &mut dyn std::io::Write,
    ) -> Result<Vec<ExportWarning>, ExportError> {
        let options = *options;
        let (bytes, warnings) = self.call(move |kernel| {
            let mut buf = Vec::new();
            kernel
                .export_with_options(handle, format, &options, &mut buf)
                .map(|warnings| (buf, warnings))
        })??;
        writer
            .write_all(&bytes)
            .map_err(|e| ExportError::IoError(e.to_string()))?;
        Ok(warnings)
    }

    /// Run a query against a geometry handle on the kernel thread.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`query_async`](Self::query_async) instead.
    pub fn query(&self, query: &GeometryQuery) -> Result<Value, QueryError> {
        let query = query.clone();
        self.call(move |kernel| kernel.query(&query))?
    }

    /// Task 4744 (mesh-morph β): project `(px, py, pz)` onto the closest location
    /// of the B-rep sub-shape `handle`, routed across the actor channel to the
    /// inherent `OcctKernel::closest_point_on_shape`. The `GeometryKernel` trait
    /// override (below) forwards `[f64; 3]` here so the morph boundary-node
    /// projector reaches OCCT's `BRepExtrema_DistShapeShape` through
    /// `&dyn GeometryKernel`.
    pub fn closest_point_on_shape(
        &self,
        handle: GeometryHandleId,
        px: f64,
        py: f64,
        pz: f64,
    ) -> Result<[f64; 3], QueryError> {
        self.call(move |kernel| kernel.closest_point_on_shape(handle, px, py, pz))?
    }

    /// Task 4744 (mesh-morph β): read the exact position of the B-rep vertex
    /// `handle`, routed across the actor channel to the inherent
    /// `OcctKernel::vertex_point` (`BRep_Tool::Pnt` direct). The `vertex_position`
    /// projector capability surfaced through `&dyn GeometryKernel`.
    pub fn vertex_point(&self, handle: GeometryHandleId) -> Result<[f64; 3], QueryError> {
        self.call(move |kernel| kernel.vertex_point(handle))?
    }

    /// Run a batch of queries in a single channel round-trip and return
    /// the results in order.
    ///
    /// The kernel thread fail-fast collects per-query results (stopping at
    /// the first `QueryError`) and replies with a `Result<Vec<Value>,
    /// QueryError>`. This collapses the actor-channel send/recv to a
    /// single round-trip, eliminating the N+1 latency that per-element
    /// `query` incurs in tight selector loops.
    ///
    /// As a hot-path optimization, an empty `queries` slice is
    /// short-circuited locally: the channel send/recv is skipped and
    /// `Ok(Vec::new())` is returned immediately. This matters because
    /// selectors built on `extract_edges` / `extract_faces` may produce
    /// an empty handle list for shapes with no sub-shapes of the
    /// requested kind, and forcing those calls through the actor channel
    /// for a guaranteed-empty reply is pure overhead.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn query_many(&self, queries: &[GeometryQuery]) -> Result<Vec<Value>, QueryError> {
        // Empty-batch fast path: skip the actor channel round-trip
        // entirely. The kernel-thread closure would itself produce
        // `Ok(Vec::new())`, so the result is identical.
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let batch = queries.to_vec();
        // Fail-fast collect: Result<Vec<_>, _>'s FromIterator short-circuits
        // on the first Err, so no FFI call is issued after a query fails.
        let values: Vec<Value> = self.call(move |kernel| {
            batch
                .iter()
                .map(|q| kernel.query(q))
                .collect::<Result<Vec<Value>, QueryError>>()
        })??;
        debug_assert_query_many_invariant(queries, &values);
        Ok(values)
    }

    /// Tessellate a geometry handle into a mesh on the kernel thread.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`tessellate_async`](Self::tessellate_async) instead.
    pub fn tessellate(&self, handle: GeometryHandleId, tolerance: f64) -> Result<Mesh, TessError> {
        self.call(move |kernel| kernel.tessellate(handle, tolerance))?
    }

    /// Tessellate a geometry handle with its topology side channel on the
    /// kernel thread.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn tessellate_with_topology(
        &self,
        handle: GeometryHandleId,
        tolerance: f64,
    ) -> Result<TessellatedBody, GeometryError> {
        self.call(move |kernel| kernel.tessellate_with_topology(handle, tolerance))?
    }

    /// Compute the sampled max facet-chord deviation of `mesh` from the exact
    /// BRep of `handle`, in SI metres.
    ///
    /// Mirrors [`OcctKernel::measure_mesh_deviation`] across the channel:
    /// clones the mesh vertices/indices (normals are not needed by the
    /// metric), blocks on the result, and maps `Ok(d)` → `Some(d)`. Returns
    /// `None` on channel failure or kernel error (honest absence, B3).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn measure_mesh_deviation(
        &self,
        handle: GeometryHandleId,
        mesh: &Mesh,
    ) -> Option<f64> {
        let mesh = Mesh {
            vertices: mesh.vertices.clone(),
            indices: mesh.indices.clone(),
            normals: None,
        };
        self.call(move |kernel| kernel.measure_mesh_deviation(handle, &mesh))
            .ok()? // channel failure → None
            .ok() // kernel error (InvalidHandle, FFI error) → None
    }

    /// Assemble N placed product solids into a single `TopoDS_Compound` handle
    /// for multi-body STEP export (T7 `make_compound`).
    ///
    /// Blocks until the kernel thread has built the compound. Source handles
    /// remain valid after the call.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn make_compound(
        &self,
        handles: &[GeometryHandleId],
    ) -> Result<GeometryHandle, GeometryError> {
        let handles = handles.to_vec();
        self.call(move |kernel| kernel.make_compound(&handles))?
    }

    /// Split `op.target` with a cutting plane via `BRepAlgoAPI_Splitter`,
    /// returning the result solid handles. Blocks until the kernel thread has
    /// split the target.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn execute_split(
        &self,
        op: &GeometryOp,
    ) -> Result<Vec<GeometryHandleId>, GeometryError> {
        let op = op.clone();
        self.call(move |kernel| kernel.execute_split(&op))?
    }

    /// Extract the unique edges of a shape, storing each as a new handle on
    /// the kernel thread, and return the resulting list of handle ids.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`extract_edges_async`](Self::extract_edges_async) instead.
    pub fn extract_edges(
        &self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.call(move |kernel| kernel.extract_edges(handle))?
    }

    /// Extract the unique faces of a shape, storing each as a new handle on
    /// the kernel thread, and return the resulting list of handle ids.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`extract_faces_async`](Self::extract_faces_async) instead.
    pub fn extract_faces(
        &self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.call(move |kernel| kernel.extract_faces(handle))?
    }

    /// Extract the unique vertices of a shape, storing each as a new handle on
    /// the kernel thread, and return the resulting list of handle ids.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context. Use
    /// [`extract_vertices_async`](Self::extract_vertices_async) instead.
    pub fn extract_vertices(
        &self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.call(move |kernel| kernel.extract_vertices(handle))?
    }

    /// Execute `op` on the kernel thread, returning the result handle and
    /// any kernel-emitted [`AttributeHistory`] for the op.
    ///
    /// Forwards to `OcctKernel::execute_with_history`, the single
    /// op-to-history lowering: a history op returns its op-specific
    /// `AttributeHistory` variant, and every other op returns
    /// `AttributeHistory::None`, functionally identical to
    /// [`OcctKernelHandle::execute`].
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 5a / #2573, step-8).
    pub fn execute_with_history(
        &self,
        op: &GeometryOp,
    ) -> Result<(GeometryHandle, AttributeHistory), GeometryError> {
        let op = op.clone();
        self.call(move |kernel| kernel.execute_with_history(&op))?
    }

    /// Reset the kernel thread's `OcctKernel`: evict every resident native
    /// shape and clear the derived caches while keeping `next_id` monotonic
    /// (see `OcctKernel::reset`), bounding OCCT native memory across GUI
    /// whole-file reloads.
    ///
    /// Routed over the actor channel because `OcctKernel` is `!Send` and lives
    /// on the dedicated OS thread. Blocks until the kernel thread confirms;
    /// safe from both sync and async contexts (via `off_async_worker`). A dead
    /// kernel thread is a silent no-op — there is nothing left to reset. Takes
    /// `&self` because the actor channel sender only needs a shared borrow; the
    /// `GeometryKernel::reset` override takes `&mut self` and delegates here.
    pub fn reset(&self) {
        off_async_worker(|| {
            let _ = self.call(|kernel| kernel.reset());
        });
    }

    /// Free one shape; the contract is [`GeometryKernel::release`].
    ///
    /// Routed over the actor channel so the shape is freed on the kernel's own
    /// thread. Blocks until the kernel confirms; safe from both sync and async
    /// contexts (via `off_async_worker`). Unlike [`Self::reset`], a dead kernel
    /// thread is an error: the caller must learn the shape was not released.
    pub fn release(&self, handle: GeometryHandleId) -> Result<(), GeometryError> {
        off_async_worker(|| self.call(move |kernel| kernel.release(handle)))?
    }

    // --- Async companion methods ---
    //
    // Safe to call from within a tokio async execution context (unlike the
    // sync methods which use blocking_send/blocking_recv and will panic).

    /// Execute a geometry operation on the kernel thread (async version).
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn execute_async(&self, op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
        let op = op.clone();
        self.call_async(move |kernel| kernel.execute(&op)).await?
    }

    /// Run a query against a geometry handle on the kernel thread (async version).
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn query_async(&self, query: &GeometryQuery) -> Result<Value, QueryError> {
        let query = query.clone();
        self.call_async(move |kernel| kernel.query(&query)).await?
    }

    /// Export a geometry handle to the given format (async version).
    ///
    /// Returns the exported bytes directly instead of taking `&mut dyn Write`,
    /// because writer references cannot be held across await points and would
    /// make the future `!Send`.
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn export_async(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
    ) -> Result<Vec<u8>, ExportError> {
        self.call_async(move |kernel| export_bytes(kernel, handle, format))
            .await?
    }

    /// Tessellate a geometry handle into a mesh (async version).
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn tessellate_async(
        &self,
        handle: GeometryHandleId,
        tolerance: f64,
    ) -> Result<Mesh, TessError> {
        self.call_async(move |kernel| kernel.tessellate(handle, tolerance))
            .await?
    }

    /// Extract the unique edges of a shape (async version).
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn extract_edges_async(
        &self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.call_async(move |kernel| kernel.extract_edges(handle))
            .await?
    }

    /// Extract the unique faces of a shape (async version).
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn extract_faces_async(
        &self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.call_async(move |kernel| kernel.extract_faces(handle))
            .await?
    }

    /// Extract the unique vertices of a shape (async version).
    ///
    /// Safe to call from within a tokio async execution context.
    pub async fn extract_vertices_async(
        &self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        self.call_async(move |kernel| kernel.extract_vertices(handle))
            .await?
    }
}

impl OcctKernelHandle {
    /// Fuse `left` and `right` via `BRepAlgoAPI_Fuse` and return the
    /// fused-result handle id alongside the per-parent face/edge history
    /// records (Modified / Generated / Deleted) emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::boolean_fuse_with_history`] across the
    /// kernel-thread channel, including how that method classifies the
    /// result handle's `BRepKind` (not a fixed `Solid`: a multi-body or
    /// empty result is `Compound`).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 2590, step-14).
    pub fn boolean_fuse_with_history(
        &self,
        left: GeometryHandleId,
        right: GeometryHandleId,
    ) -> Result<(GeometryHandleId, BooleanOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.boolean_fuse_with_history(left, right))??;
        Ok((handle.id, records))
    }

    /// Cut `left` by `right` via `BRepAlgoAPI_Cut` (left − right) and return
    /// the cut-result handle id alongside the per-parent face/edge history
    /// records (Modified / Generated / Deleted) emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::boolean_cut_with_history`] across the
    /// kernel-thread channel, including how that method classifies the
    /// result handle's `BRepKind` (not a fixed `Solid`: a multi-body or
    /// empty result is `Compound`).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 2656, step-2).
    pub fn boolean_cut_with_history(
        &self,
        left: GeometryHandleId,
        right: GeometryHandleId,
    ) -> Result<(GeometryHandleId, BooleanOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.boolean_cut_with_history(left, right))??;
        Ok((handle.id, records))
    }

    /// Compute the intersection of `left` and `right` via `BRepAlgoAPI_Common`
    /// (A ∩ B) and return the result handle id alongside the per-parent face/edge
    /// history records (Modified / Generated / Deleted) emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::boolean_common_with_history`] across the
    /// kernel-thread channel, including how that method classifies the
    /// result handle's `BRepKind` (not a fixed `Solid`: a multi-body or
    /// empty result is `Compound`).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 2656, step-4).
    pub fn boolean_common_with_history(
        &self,
        left: GeometryHandleId,
        right: GeometryHandleId,
    ) -> Result<(GeometryHandleId, BooleanOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.boolean_common_with_history(left, right))??;
        Ok((handle.id, records))
    }

    /// Apply `BRepFilletAPI_MakeFillet` to every edge of `shape` with the
    /// given `radius`, returning the modified-result handle id alongside the
    /// per-parent face/edge history records (Modified / Generated / Deleted)
    /// emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::fillet_with_history`] across the kernel-thread
    /// channel.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 2655, step-2).
    pub fn fillet_with_history(
        &self,
        shape: GeometryHandleId,
        radius: f64,
    ) -> Result<(GeometryHandleId, LocalFeatureOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.fillet_with_history(shape, radius))??;
        Ok((handle.id, records))
    }

    /// Apply `BRepFilletAPI_MakeFillet` to ONLY the selected `edges` of `shape`
    /// (a curated subset) with the given `radius`, returning the
    /// modified-result handle id alongside the per-parent face/edge history
    /// records (Modified / Generated / Deleted) emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::fillet_edges_with_history`] across the
    /// kernel-thread channel. An empty `edges` slice is rejected — the
    /// all-edges path is [`Self::fillet_with_history`].
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Curated edge-selection seam (task 3205).
    pub fn fillet_edges_with_history(
        &self,
        shape: GeometryHandleId,
        radius: f64,
        edges: &[GeometryHandleId],
    ) -> Result<(GeometryHandleId, LocalFeatureOpHistoryRecords), GeometryError> {
        let edges = edges.to_vec();
        let (handle, records) =
            self.call(move |kernel| kernel.fillet_edges_with_history(shape, radius, &edges))??;
        Ok((handle.id, records))
    }

    /// Apply `BRepFilletAPI_MakeChamfer` to every edge of `shape` with the
    /// given `distance`, returning the modified-result handle id alongside the
    /// per-parent face/edge history records (Modified / Generated / Deleted)
    /// emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::chamfer_with_history`] across the kernel-thread
    /// channel.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 2655, step-6).
    pub fn chamfer_with_history(
        &self,
        shape: GeometryHandleId,
        distance: f64,
    ) -> Result<(GeometryHandleId, LocalFeatureOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.chamfer_with_history(shape, distance))??;
        Ok((handle.id, records))
    }

    /// Apply `BRepFilletAPI_MakeChamfer` to ONLY the selected `edges` of `shape`
    /// (a curated subset) with the given `distance`, returning the
    /// modified-result handle id alongside the per-parent face/edge history
    /// records (Modified / Generated / Deleted) emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::chamfer_edges_with_history`] across the
    /// kernel-thread channel. An empty `edges` slice is rejected — the
    /// all-edges path is [`Self::chamfer_with_history`].
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Curated edge-selection seam (task 4185).
    pub fn chamfer_edges_with_history(
        &self,
        shape: GeometryHandleId,
        distance: f64,
        edges: &[GeometryHandleId],
    ) -> Result<(GeometryHandleId, LocalFeatureOpHistoryRecords), GeometryError> {
        let edges = edges.to_vec();
        let (handle, records) =
            self.call(move |kernel| kernel.chamfer_edges_with_history(shape, distance, &edges))??;
        Ok((handle.id, records))
    }

    /// Apply `BRepFilletAPI_MakeChamfer` with ASYMMETRIC setbacks (`d1`/`d2`) to
    /// a curated subset of `edges` of `shape`, returning the modified-result
    /// handle id alongside the per-parent face/edge history records
    /// (Modified / Generated / Deleted) emitted by the algorithm.
    ///
    /// Mirrors [`OcctKernel::chamfer_asymmetric_edges_with_history`] across the
    /// kernel-thread channel.
    /// An empty `edges` slice means ALL edges (back-compat); both `d1` and `d2`
    /// must be finite positive.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Curated edge-selection seam (task 4185, β).
    pub fn chamfer_asymmetric_edges_with_history(
        &self,
        shape: GeometryHandleId,
        d1: f64,
        d2: f64,
        edges: &[GeometryHandleId],
    ) -> Result<(GeometryHandleId, LocalFeatureOpHistoryRecords), GeometryError> {
        let edges = edges.to_vec();
        let (handle, records) = self.call(move |kernel| {
            kernel.chamfer_asymmetric_edges_with_history(shape, d1, d2, &edges)
        })??;
        Ok((handle.id, records))
    }

    /// Extrude `profile` by `distance` (SI metres) via
    /// `OcctKernel::extrude_with_history` on the kernel thread, returning
    /// `(handle_id, SweepOpHistoryRecords)` in the call shape of
    /// [`boolean_fuse_with_history`](Self::boolean_fuse_with_history).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 5a / #2573, step-8).
    pub fn extrude_with_history(
        &self,
        profile: GeometryHandleId,
        distance: f64,
    ) -> Result<(GeometryHandleId, SweepOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.extrude_with_history(profile, distance))??;
        Ok((handle.id, records))
    }

    /// Revolve `profile` via `OcctKernel::revolve_with_history` on the kernel
    /// thread, returning `(handle_id, SweepOpHistoryRecords)`.
    ///
    /// `axis_origin` and `axis_dir` are 3-element arrays in metres /
    /// (dimensionless direction); `angle_rad` is the revolve angle in
    /// radians. Validation thresholds match
    /// [`OcctKernel::revolve_with_history`] (axis must be finite +
    /// magnitude > AXIS_MAG_SQ_MIN; angle must be finite + magnitude >
    /// ANGLE_ABS_MIN).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 5a / #2573, step-10).
    pub fn revolve_with_history(
        &self,
        profile: GeometryHandleId,
        axis_origin: [f64; 3],
        axis_dir: [f64; 3],
        angle_rad: f64,
    ) -> Result<(GeometryHandleId, SweepOpHistoryRecords), GeometryError> {
        let (handle, records) = self.call(move |kernel| {
            kernel.revolve_with_history(profile, axis_origin, axis_dir, angle_rad)
        })??;
        Ok((handle.id, records))
    }

    /// Sweep `profile` along `path` via `OcctKernel::sweep_with_history` on
    /// the kernel thread, returning `(handle_id, SweepOpHistoryRecords)`.
    ///
    /// Sweep is single-parent — the profile is the operand whose
    /// sub-shapes propagate to the result; the path is the spine along
    /// which the profile is swept. `parent_index` in every record is
    /// `0`. `start_cap_face_indices` carries the FirstShape() face
    /// index (profile-as-placed); `end_cap_face_indices` carries the
    /// LastShape() face index (profile at the spine end).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 5b / #2619, step-4).
    pub fn sweep_with_history(
        &self,
        profile: GeometryHandleId,
        path: GeometryHandleId,
    ) -> Result<(GeometryHandleId, SweepOpHistoryRecords), GeometryError> {
        let (handle, records) =
            self.call(move |kernel| kernel.sweep_with_history(profile, path))??;
        Ok((handle.id, records))
    }

    /// Loft through `profiles` via `OcctKernel::loft_with_history` on the
    /// kernel thread, returning `(handle_id, LoftOpHistoryRecords)`.
    ///
    /// Loft is **multi-parent** — each profile section indexed `0..N-1`
    /// is a distinct parent, and the `parent_index` field in every
    /// `face_generated` record denotes the section index. The result
    /// `LoftOpHistoryRecords` carries per-section
    /// `BRepOffsetAPI_ThruSections::GeneratedFace(edge)` correspondences
    /// alongside the FirstShape/LastShape cap-face indices (populated
    /// under the hard-coded `is_solid=true` semantics).
    ///
    /// # Errors
    ///
    /// `GeometryError::OperationFailed("Loft requires at least 2 profiles")`
    /// when `profiles.len() < 2`. Mirrors the `GeometryOp::Loft` arm of
    /// `OcctKernel::execute` and the C++ `make_loft_with_history`
    /// validation.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    ///
    /// Part of v0.2 persistent-naming-v2 (task 5b / #2619, step-6).
    pub fn loft_with_history(
        &self,
        profiles: &[GeometryHandleId],
    ) -> Result<(GeometryHandleId, LoftOpHistoryRecords), GeometryError> {
        let profiles = profiles.to_vec();
        let (handle, records) = self.call(move |kernel| kernel.loft_with_history(&profiles))??;
        Ok((handle.id, records))
    }
}

/// Test fixtures, compiled only with the `test-fixtures` cargo feature; each
/// mirrors one `OcctKernel::*_for_test` helper in `lib.rs` across the channel.
#[cfg(feature = "test-fixtures")]
impl OcctKernelHandle {
    /// Test-fixture: build a `width × height` rect_face profile on the
    /// kernel thread and return its handle id (registered with
    /// `BRepKind::Face`). Only compiled when the `test-fixtures` cargo
    /// feature is enabled — mirrors the `OcctKernel::store_*_for_test`
    /// pattern in `lib.rs`.
    ///
    /// Used by `extrude_with_history_integration` /
    /// `revolve_with_history_integration` tests (and the future task-5a
    /// e2e variants) to construct planar profiles without a source-level
    /// face constructor.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn make_rect_profile_for_test(
        &self,
        width: f64,
        height: f64,
    ) -> Result<GeometryHandleId, GeometryError> {
        Ok(self.call(move |kernel| kernel.store_rect_face_for_test(width, height))?)
    }

    /// Test-fixture: build a `width × height` rect_face profile in the
    /// **XZ plane** centered at `(cx, cy, cz)` on the kernel thread, and
    /// return its handle id (registered with `BRepKind::Face`). Variant of
    /// `make_rect_profile_for_test` purpose-built for the
    /// `revolve_with_history` integration test: the rect is placed in a
    /// plane containing the Z-axis (XZ plane), so revolving about Z
    /// produces a non-degenerate solid. `width` becomes the radial
    /// dimension; `height` becomes the axial dimension. The `(cx, cy, cz)`
    /// translation lets the caller offset the profile clear of the
    /// rotation axis (an on-axis rect would produce a degenerate revolved
    /// solid).
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn make_rect_profile_at_for_test(
        &self,
        width: f64,
        height: f64,
        cx: f64,
        cy: f64,
        cz: f64,
    ) -> Result<GeometryHandleId, GeometryError> {
        Ok(self.call(move |kernel| kernel.store_rect_face_at_for_test(width, height, cx, cy, cz))?)
    }

    /// Test-fixture: build a triangular face profile in the plane Y=cy
    /// with vertices (x1, cy, z1), (x2, cy, z2), (x3, cy, z3) on the
    /// kernel thread, and return its handle id (registered with
    /// `BRepKind::Face`). Used by the revolve history regression test
    /// (task 2636, step-3) to exercise a non-rectangular profile.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    #[allow(clippy::too_many_arguments)] // 3 vertex coords + cy is intrinsic to triangle-profile geometry; struct wrapping adds noise.
    pub fn make_triangle_profile_at_for_test(
        &self,
        x1: f64,
        z1: f64,
        x2: f64,
        z2: f64,
        x3: f64,
        z3: f64,
        cy: f64,
    ) -> Result<GeometryHandleId, GeometryError> {
        Ok(self.call(move |kernel| {
            kernel.store_triangle_face_at_for_test(x1, z1, x2, z2, x3, z3, cy)
        })?)
    }

    /// Test-fixture: return the outward unit normal `[nx, ny, nz]` for the
    /// face identified by `face`, routed through the actor channel to the
    /// dedicated kernel thread.
    ///
    /// Mirrors [`OcctKernel::face_outward_unit_normal_for_test`] and is
    /// intended for integration tests that previously hand-parsed the
    /// `{"x":.., "y":.., "z":..}` JSON returned by
    /// `GeometryQuery::FaceNormal`. Replacing that ad-hoc serde_json parse
    /// with this typed helper decouples tests from the wire encoding.
    ///
    /// # Errors
    ///
    /// Propagates `QueryError::InvalidHandle` or `QueryError::QueryFailed`
    /// from the underlying kernel call, and [`ChannelDied`] (converted to a
    /// `QueryError`) if the kernel thread has exited.
    ///
    /// # Panics
    ///
    /// Panics if called from within a tokio async execution context.
    pub fn face_outward_unit_normal_for_test(
        &self,
        face: GeometryHandleId,
    ) -> Result<[f64; 3], QueryError> {
        self.call(move |kernel| kernel.face_outward_unit_normal_for_test(face))?
    }
}

/// The kernel thread's `OcctKernel` is stateless across warm starts, so the
/// handle answers directly with no channel round-trip.
impl WarmStartable for OcctKernelHandle {
    fn warm_state(&self) -> Option<OpaqueState> {
        None
    }

    fn with_warm_state(&mut self, _state: OpaqueState) {}
}

impl GeometryKernel for OcctKernelHandle {
    fn execute(&mut self, op: &GeometryOp) -> Result<GeometryHandle, GeometryError> {
        // Delegate to inherent method (which only needs &self).
        OcctKernelHandle::execute(self, op)
    }

    /// Override the trait no-op default: `OcctKernel` owns a growing table of
    /// native B-rep shapes that must be freed on whole-file reload. Delegates
    /// to the channel-routed inherent `OcctKernelHandle::reset` (which only
    /// needs `&self`).
    fn reset(&mut self) {
        OcctKernelHandle::reset(self)
    }

    /// Delegates to the channel-routed inherent `OcctKernelHandle::release`.
    fn release(&mut self, handle: GeometryHandleId) -> Result<(), GeometryError> {
        OcctKernelHandle::release(self, handle)
    }

    fn query(&self, query: &GeometryQuery) -> Result<Value, QueryError> {
        OcctKernelHandle::query(self, query)
    }

    /// Override the trait default with a real channel-routed batched
    /// implementation. Delegates to the inherent `query_many` (which
    /// only needs `&self`).
    fn query_many(&self, queries: &[GeometryQuery]) -> Result<Vec<Value>, QueryError> {
        OcctKernelHandle::query_many(self, queries)
    }

    /// Task 4744 (mesh-morph β): override the honest-absence trait default with
    /// the real channel-routed projection. Forwards `[f64; 3]` to the inherent
    /// `OcctKernelHandle::closest_point_on_shape(handle, px, py, pz)` (which
    /// routes to OCCT's BRepExtrema). This is the cycle-free projection seam:
    /// `reify-mesh-morph` reaches it through `&dyn GeometryKernel` without
    /// naming `OcctKernel`.
    fn closest_point_on_shape(
        &self,
        handle: GeometryHandleId,
        point: [f64; 3],
    ) -> Result<[f64; 3], QueryError> {
        OcctKernelHandle::closest_point_on_shape(self, handle, point[0], point[1], point[2])
    }

    /// Task 4744 (mesh-morph β): override the honest-absence trait default with
    /// the real channel-routed vertex-position read. Delegates to the inherent
    /// `OcctKernelHandle::vertex_point` (`BRep_Tool::Pnt` direct).
    fn vertex_point(&self, handle: GeometryHandleId) -> Result<[f64; 3], QueryError> {
        OcctKernelHandle::vertex_point(self, handle)
    }

    fn export(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        writer: &mut dyn std::io::Write,
    ) -> Result<(), ExportError> {
        OcctKernelHandle::export(self, handle, format, writer)
    }

    /// Override the trait default with a real channel-routed implementation
    /// so OCCT actually selects the STEP schema. Delegates to the inherent
    /// `export_with_options` (which only needs `&self`).
    fn export_with_options(
        &self,
        handle: GeometryHandleId,
        format: ExportFormat,
        options: &ExportOptions,
        writer: &mut dyn std::io::Write,
    ) -> Result<Vec<ExportWarning>, ExportError> {
        OcctKernelHandle::export_with_options(self, handle, format, options, writer)
    }

    fn tessellate(&self, handle: GeometryHandleId, tolerance: f64) -> Result<Mesh, TessError> {
        OcctKernelHandle::tessellate(self, handle, tolerance)
    }

    fn tessellate_with_topology(
        &self,
        handle: GeometryHandleId,
        tolerance: f64,
    ) -> Result<TessellatedBody, GeometryError> {
        OcctKernelHandle::tessellate_with_topology(self, handle, tolerance)
    }

    /// Override the trait default with a real channel-routed implementation
    /// (T7 `make_compound`). Delegates to the inherent `make_compound`.
    fn make_compound(
        &mut self,
        handles: &[GeometryHandleId],
    ) -> Result<GeometryHandle, GeometryError> {
        OcctKernelHandle::make_compound(self, handles)
    }

    /// Override the trait default with a real channel-routed implementation.
    /// Delegates to the inherent `execute_split` (which only needs `&self`).
    fn execute_split(
        &mut self,
        op: &GeometryOp,
    ) -> Result<Vec<GeometryHandleId>, GeometryError> {
        OcctKernelHandle::execute_split(self, op)
    }

    /// Override the trait default with a real channel-routed implementation.
    /// Delegates to the inherent `extract_edges` (which only needs `&self`).
    fn extract_edges(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        OcctKernelHandle::extract_edges(self, handle)
    }

    /// Override the trait default with a real channel-routed implementation.
    /// Delegates to the inherent `extract_faces` (which only needs `&self`).
    fn extract_faces(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        OcctKernelHandle::extract_faces(self, handle)
    }

    /// Override the trait default with a real channel-routed implementation.
    /// Delegates to the inherent `extract_vertices` (which only needs `&self`).
    fn extract_vertices(
        &mut self,
        handle: GeometryHandleId,
    ) -> Result<Vec<GeometryHandleId>, QueryError> {
        OcctKernelHandle::extract_vertices(self, handle)
    }

    /// Override the trait default with a real channel-routed implementation
    /// that surfaces kernel-emitted [`AttributeHistory`] from
    /// `OcctKernel::execute_with_history`. Delegates to the inherent
    /// `execute_with_history` (which only needs `&self`).
    fn execute_with_history(
        &mut self,
        op: &GeometryOp,
    ) -> Result<(GeometryHandle, AttributeHistory), GeometryError> {
        OcctKernelHandle::execute_with_history(self, op)
    }

    /// Override the default-absent trait method with a real channel-routed
    /// implementation. Delegates to the inherent
    /// [`measure_mesh_deviation`](OcctKernelHandle::measure_mesh_deviation)
    /// (which only needs `&self`).
    ///
    /// Returns `Some(metres)` on success; `None` on channel failure or invalid
    /// handle (honest absence, B3 — mirrors the default for non-OCCT kernels).
    fn measure_mesh_deviation(
        &self,
        handle: GeometryHandleId,
        mesh: &Mesh,
    ) -> Option<f64> {
        OcctKernelHandle::measure_mesh_deviation(self, handle, mesh)
    }
}
