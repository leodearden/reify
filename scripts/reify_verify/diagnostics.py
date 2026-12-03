"""diagnostics — the prefixes that mark a stderr line as verify.sh's own warning or error,
or as the error of a lib verify.sh sources, the line an internal error prints, and
emit, which writes diagnostic lines to fd 2.

It imports nothing from the package, so every module that prints a diagnostic
can import it. The `verify.sh: WARNING: invalid ...` lines in knobs and retry
keep bash's colon form byte for byte and do not use WARNING.
"""

import os


def error_prefix(script: str) -> str:
    """The prefix `script` prints before an error."""
    return f"{script}: ERROR — "


WARNING = "verify.sh: WARNING — "
ERROR = error_prefix("verify.sh")


def internal_error(err: BaseException) -> str:
    """PRD D8's one line for an internal Python error: its type and its message, on one line."""
    message = " ".join(str(err).splitlines())
    return f"{ERROR}internal: {type(err).__name__}: {message}"


def emit(lines: tuple[str, ...]) -> None:
    """Write each line to fd 2 with one unbuffered write, so it is never interleaved mid-line."""
    for line in lines:
        os.write(2, f"{line}\n".encode("utf-8"))
