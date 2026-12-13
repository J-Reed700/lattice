import atexit
import contextlib
import io
import json
import os
import sys
import time

NONCE = "__NONCE__"
_OUT = sys.stdout
MAX_FIELD_CHARS = 4_096
_TRUNCATED_SUFFIX = "... [truncated]"
_failed = []


def _cap_text(value, limit=MAX_FIELD_CHARS):
    if value is None or len(value) <= limit:
        return value
    keep = max(0, limit - len(_TRUNCATED_SUFFIX))
    return value[:keep] + _TRUNCATED_SUFFIX


def _emit(name, status, printed, error, elapsed):
    line = json.dumps(
        {
            "caseId": name,
            "status": status,
            "actual": None,
            "printed": _cap_text(printed),
            "error": _cap_text(error),
            "elapsedMs": elapsed,
        }
    )
    _OUT.write(NONCE + line + "\n")
    _OUT.flush()


@contextlib.contextmanager
def case(name):
    sink = io.StringIO()
    started = time.perf_counter()
    status = "passed"
    error = None
    try:
        with contextlib.redirect_stdout(sink):
            yield
    except AssertionError as caught:
        status = "failed"
        error = str(caught) or None
    except BaseException as caught:
        status = "error"
        text = str(caught)
        error = type(caught).__name__ + ": " + text if text else type(caught).__name__
    elapsed = int((time.perf_counter() - started) * 1000)
    if status != "passed":
        _failed.append(name)
    _emit(name, status, sink.getvalue().rstrip("\r\n"), error, elapsed)


def _finish():
    if _failed:
        _OUT.flush()
        if sys.stdout is not _OUT:
            try:
                sys.stdout.flush()
            except Exception:
                pass
        try:
            sys.stderr.flush()
        except Exception:
            pass
        os._exit(1)


atexit.register(_finish)
