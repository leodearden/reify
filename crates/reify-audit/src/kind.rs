#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    const PREFIXED: Layout = Layout::Prefixed { line: false };
    const PREFIXED_LINE: Layout = Layout::Prefixed { line: true };

    /// Every kind with its expected `(pattern, token, locus, layout)`. The
    /// tokens are the summary prefixes the detectors emit, byte for byte.
    fn table() -> Vec<(Kind, Pattern, &'static str, Locus, Layout)> {
        use Locus::{Line, Path, Run, Task};
        use Pattern as P;
        vec![
            (Kind::PTodo(PtodoKind::Untracked), P::PTodo, "untracked", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::MalformedCite), P::PTodo, "malformed-cite", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::PhantomTracking), P::PTodo, "phantom-tracking", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::BareIgnore), P::PTodo, "bare-ignore", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::Orphaned), P::PTodo, "orphaned", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::ParkedOnAnchor), P::PTodo, "parked-on-anchor", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::UnknownId), P::PTodo, "unknown-id", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::GAllowOrphaned), P::PTodo, "g-allow-orphaned", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::GAllowUnknownId), P::PTodo, "g-allow-unknown-id", Line, PREFIXED_LINE),
            (Kind::PTodo(PtodoKind::TaskCitesDeletedPath), P::PTodo, "task-cites-deleted-path", Task, PREFIXED),
            (Kind::PTodo(PtodoKind::TaskCitesRenamedPath), P::PTodo, "task-cites-renamed-path", Task, PREFIXED),
            (Kind::PDsSentinel, P::PDsSentinel, "ds-sentinel", Line, PREFIXED_LINE),
            (Kind::PDiag(PdiagKind::Ratchet), P::PDiag, "pdiag-ratchet", Path, PREFIXED),
            (Kind::PDiag(PdiagKind::BaselineStale), P::PDiag, "pdiag-baseline-stale", Path, PREFIXED),
            (Kind::PDiag(PdiagKind::BaselineUnreadable), P::PDiag, "pdiag-baseline-unreadable", Path, PREFIXED),
            (Kind::PDiag(PdiagKind::CensusEmpty), P::PDiag, "pdiag-census-empty", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::UndocumentedName), P::PDocCover, "undocumented-name", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::StaleAllowEntry), P::PDocCover, "stale-allow-entry", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::FabricatedName), P::PDocCover, "fabricated-name", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::AllowMissingReason), P::PDocCover, "allow-missing-reason", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::StaleBaselineEntry), P::PDocCover, "stale-baseline-entry", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::CensusEmpty), P::PDocCover, "census-empty", Path, PREFIXED),
            (Kind::PDocCover(PdocCoverKind::NoChunks), P::PDocCover, "no-chunks", Path, PREFIXED),
            (
                Kind::PDeliveredCheckPath(PdeliveredCheckKind::UnsatisfiablePath),
                P::PDeliveredCheckPath,
                "delivered-check-unsatisfiable-path",
                Task,
                PREFIXED,
            ),
            (
                Kind::PDeliveredCheckPath(PdeliveredCheckKind::VacuousAbsentPath),
                P::PDeliveredCheckPath,
                "delivered-check-vacuous-absent-path",
                Task,
                PREFIXED,
            ),
            (Kind::PManifestCite(PciteKind::FabricatedCite), P::PManifestCite, "fabricated-cite", Line, PREFIXED),
            (Kind::PManifestCite(PciteKind::AllowMissingReason), P::PManifestCite, "allow-missing-reason", Line, PREFIXED),
            (Kind::PPrdStatus(PprdStatusKind::StaleStatusHeader), P::PPrdStatus, "stale-status-header", Path, PREFIXED),
            (
                Kind::PPrdStatus(PprdStatusKind::CiteStatusContradiction),
                P::PPrdStatus,
                "cite-status-contradiction",
                Line,
                PREFIXED,
            ),
            (Kind::PLineCite(PlineCiteKind::LineCite), P::PLineCite, "line-cite", Line, PREFIXED),
            (Kind::PLineCite(PlineCiteKind::AllowMissingReason), P::PLineCite, "allow-missing-reason", Line, PREFIXED),
            (Kind::PLineCite(PlineCiteKind::StaleBaselineEntry), P::PLineCite, "stale-baseline-entry", Path, PREFIXED),
            (Kind::PLineCite(PlineCiteKind::ScopeEmpty), P::PLineCite, "scope-empty", Path, PREFIXED),
            (Kind::POldCoreHold(PoldCoreKind::HoldMissed), P::POldCoreHold, "hold-missed", Task, PREFIXED),
            (
                Kind::POldCoreHold(PoldCoreKind::HoldMissedRegistrationOnly),
                P::POldCoreHold,
                "hold-missed-registration-only",
                Task,
                PREFIXED,
            ),
            (Kind::POldCoreHold(PoldCoreKind::HolderState), P::POldCoreHold, "holder-state", Task, PREFIXED),
            (Kind::POldCoreHold(PoldCoreKind::HoldListInvalid), P::POldCoreHold, "hold-list-invalid", Path, PREFIXED),
            (Kind::P1ProducerOrphan, P::P1ProducerOrphan, "producer-orphan", Task, PREFIXED),
            (Kind::P1TaskUnexamined(UnexaminedScope::Task), P::P1TaskUnexamined, "task-unexamined", Task, PREFIXED),
            (Kind::P1TaskUnexamined(UnexaminedScope::Run), P::P1TaskUnexamined, "task-unexamined", Run, PREFIXED),
            (
                Kind::P5LivePathUnexamined(UnexaminedScope::Task),
                P::P5LivePathUnexamined,
                "live-path-unexamined",
                Task,
                PREFIXED,
            ),
            (
                Kind::P5LivePathUnexamined(UnexaminedScope::Run),
                P::P5LivePathUnexamined,
                "live-path-unexamined",
                Run,
                PREFIXED,
            ),
            (Kind::PDeadCodeUnexamined, P::PDeadCodeUnexamined, "dead-code-unexamined", Run, PREFIXED),
            (Kind::PUntestedUnexamined, P::PUntestedUnexamined, "untested-unexamined", Run, PREFIXED),
            (
                Kind::PLayerViolationUnexamined,
                P::PLayerViolationUnexamined,
                "layer-violation-unexamined",
                Run,
                PREFIXED,
            ),
            (Kind::P2ConsumerStub, P::P2ConsumerStub, "consumer-stub", Task, Layout::Bare),
            (Kind::P5PhantomDone, P::P5PhantomDone, "phantom-done", Task, Layout::Bare),
            (
                Kind::P5MetadataFilesGitignored,
                P::P5MetadataFilesGitignored,
                "metadata-files-gitignored",
                Task,
                Layout::Bare,
            ),
            (Kind::P5TestsAssertEmpty, P::P5TestsAssertEmpty, "tests-assert-empty", Task, Layout::Bare),
            (Kind::P5LivePathStranded, P::P5LivePathStranded, "live-path-stranded", Task, Layout::Bare),
            (Kind::PDeadCode, P::PDeadCode, "dead-code", Line, Layout::Bare),
            (Kind::PUntested, P::PUntested, "untested", Line, Layout::Bare),
            (Kind::PLayerViolation, P::PLayerViolation, "layer-violation", Path, Layout::Bare),
        ]
    }

    #[test]
    fn every_kind_has_its_pattern_token_locus_and_layout() {
        for (kind, pattern, token, locus, layout) in table() {
            assert_eq!(
                (kind.pattern(), kind.token(), kind.locus(), kind.layout()),
                (pattern, token, locus, layout),
                "{kind:?}",
            );
        }
    }

    #[test]
    fn all_yields_exactly_the_tables_kinds() {
        let all: Vec<Kind> = Kind::all().collect();
        let all_set: HashSet<Kind> = all.iter().copied().collect();
        assert_eq!(all.len(), all_set.len(), "Kind::all() repeats a kind");
        let table_set: HashSet<Kind> = table().into_iter().map(|row| row.0).collect();
        assert_eq!(all_set, table_set);
    }

    /// Each detector's `ALL` is exactly the kinds of its own pattern.
    #[test]
    fn each_detector_all_is_exactly_its_own_rows() {
        fn rows_of(pattern: Pattern) -> HashSet<Kind> {
            table().into_iter().filter(|row| row.1 == pattern).map(|row| row.0).collect()
        }
        fn set<T: Copy>(all: &[T], wrap: fn(T) -> Kind) -> HashSet<Kind> {
            all.iter().copied().map(wrap).collect()
        }
        assert_eq!(set(PtodoKind::ALL, Kind::PTodo), rows_of(Pattern::PTodo));
        assert_eq!(set(PdiagKind::ALL, Kind::PDiag), rows_of(Pattern::PDiag));
        assert_eq!(set(PdocCoverKind::ALL, Kind::PDocCover), rows_of(Pattern::PDocCover));
        assert_eq!(
            set(PdeliveredCheckKind::ALL, Kind::PDeliveredCheckPath),
            rows_of(Pattern::PDeliveredCheckPath),
        );
        assert_eq!(set(PciteKind::ALL, Kind::PManifestCite), rows_of(Pattern::PManifestCite));
        assert_eq!(set(PprdStatusKind::ALL, Kind::PPrdStatus), rows_of(Pattern::PPrdStatus));
        assert_eq!(set(PlineCiteKind::ALL, Kind::PLineCite), rows_of(Pattern::PLineCite));
        assert_eq!(set(PoldCoreKind::ALL, Kind::POldCoreHold), rows_of(Pattern::POldCoreHold));
        assert_eq!(
            set(UnexaminedScope::ALL, Kind::P1TaskUnexamined),
            rows_of(Pattern::P1TaskUnexamined),
        );
        assert_eq!(
            set(UnexaminedScope::ALL, Kind::P5LivePathUnexamined),
            rows_of(Pattern::P5LivePathUnexamined),
        );
        assert_eq!(PtodoKind::ALL.len(), 11);
    }

    #[test]
    fn every_pattern_is_the_pattern_of_some_kind() {
        let covered: HashSet<Pattern> = Kind::all().map(Kind::pattern).collect();
        for pattern in Pattern::ALL {
            assert!(covered.contains(pattern), "no Kind has pattern {pattern:?}");
        }
        assert_eq!(Pattern::ALL.len(), 23);
    }

    /// `(pattern, token, locus)` identifies a kind. `(pattern, token)` alone
    /// is shared only by the two scopes of each unexamined pattern.
    #[test]
    fn pattern_token_and_locus_identify_a_kind() {
        let mut by_triple: HashMap<(Pattern, &str, Locus), Kind> = HashMap::new();
        let mut by_pair: HashMap<(Pattern, &str), Vec<Kind>> = HashMap::new();
        for kind in Kind::all() {
            if let Some(other) = by_triple.insert((kind.pattern(), kind.token(), kind.locus()), kind) {
                panic!("{kind:?} and {other:?} share (pattern, token, locus)");
            }
            by_pair.entry((kind.pattern(), kind.token())).or_default().push(kind);
        }
        let shared: HashSet<Vec<Kind>> =
            by_pair.into_values().filter(|kinds| kinds.len() > 1).collect();
        let expected: HashSet<Vec<Kind>> = [Kind::P1TaskUnexamined, Kind::P5LivePathUnexamined]
            .into_iter()
            .map(|wrap| UnexaminedScope::ALL.iter().copied().map(wrap).collect())
            .collect();
        assert_eq!(shared, expected);
    }
}
