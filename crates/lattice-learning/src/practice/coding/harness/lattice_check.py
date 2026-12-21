import atexit
import contextlib
import io
import json
import os
import sys
import time

NONCE = "__NONCE__"
_OUT = sys.stdout
_TRUNCATED_SUFFIX = "... [truncated]"
# The runner keeps this many bytes of a run's output (MAX_OUTPUT_BYTES in
# lab_runtime.rs) and drops the rest. How many cases will report is unknown
# here, so each text may take a quarter of what is left: one long output is
# cut before it can push a later case's report out.
_bytes_left = 256 * 1024
_failed = []


def _encoded_size(text):
    return len(json.dumps(text)) - 2


def _cap_text(value, limit):
    if value is None or (len(value) <= limit and _encoded_size(value) <= limit):
        return value
    room = limit - len(_TRUNCATED_SUFFIX)
    low, high = 0, max(0, min(len(value), room))
    while low < high:
        middle = (low + high + 1) // 2
        if _encoded_size(value[:middle]) <= room:
            low = middle
        else:
            high = middle - 1
    return value[:low] + _TRUNCATED_SUFFIX


def _emit(name, status, printed, error, elapsed):
    global _bytes_left
    limit = _bytes_left // 4
    line = NONCE + json.dumps(
        {
            "caseId": name,
            "status": status,
            "actual": None,
            "printed": _cap_text(printed, limit),
            "error": _cap_text(error, limit),
            "elapsedMs": elapsed,
        }
    ) + "\n"
    _bytes_left = max(0, _bytes_left - len(line))
    _OUT.write(line)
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
