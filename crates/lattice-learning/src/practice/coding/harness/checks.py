import ast
import contextlib
import copy
import hashlib
import io
import json
import os
import sys
import time

BASE = os.path.dirname(globals().get("__file__") or "")
if BASE and BASE not in sys.path:
    sys.path.insert(0, BASE)

# Capture original stdout before importing learner code so sys.stdout rebinding
# in solution.py cannot hijack or silence harness framing.
_OUT = sys.stdout
# The runner keeps this many bytes of a run's output (MAX_OUTPUT_BYTES in
# lab_runtime.rs) and drops the rest, the reports of later cases included. So
# what the learner's code printed on import gets a sixteenth, and the cases
# share what is left once their own report lines are paid for.
OUTPUT_BYTES = 256 * 1024
IMPORT_BYTES = OUTPUT_BYTES // 16
TRUNCATED_SUFFIX = "... [truncated]"


def encoded_size(text):
    """The bytes `text` takes inside a report, where JSON escapes non-ASCII."""
    return len(json.dumps(text)) - 2


def cap_text(value, limit):
    """The longest start of `value` whose encoded form fits in `limit` bytes."""
    if value is None or (len(value) <= limit and encoded_size(value) <= limit):
        return value
    if limit < len(TRUNCATED_SUFFIX):
        return ""
    room = limit - len(TRUNCATED_SUFFIX)
    low, high = 0, min(len(value), room)
    while low < high:
        middle = (low + high + 1) // 2
        if encoded_size(value[:middle]) <= room:
            low = middle
        else:
            high = middle - 1
    return value[:low] + TRUNCATED_SUFFIX


SCALE_NAMES = {
    "range": range,
    "list": list,
    "tuple": tuple,
    "dict": dict,
    "set": set,
    "str": str,
    "int": int,
    "len": len,
    "sum": sum,
    "min": min,
    "max": max,
    "sorted": sorted,
    "reversed": reversed,
    "zip": zip,
    "enumerate": enumerate,
}

SCALE_NODES = (
    ast.Expression,
    ast.Constant,
    ast.Name,
    ast.Load,
    ast.Call,
    ast.keyword,
    ast.BinOp,
    ast.UnaryOp,
    ast.operator,
    ast.unaryop,
    ast.List,
    ast.Tuple,
    ast.Dict,
    ast.Set,
    ast.ListComp,
    ast.SetComp,
    ast.DictComp,
    ast.GeneratorExp,
    ast.comprehension,
    ast.Store,
    ast.Compare,
    ast.cmpop,
    ast.BoolOp,
    ast.boolop,
    ast.IfExp,
    ast.Subscript,
    ast.Slice,
)


def describe(error):
    text = str(error)
    name = type(error).__name__
    return name + ": " + text if text else name


def scale_value(source):
    tree = ast.parse(source, mode="eval")
    bound = {
        name.id
        for node in ast.walk(tree)
        if isinstance(node, ast.comprehension)
        for name in ast.walk(node.target)
        if isinstance(name, ast.Name)
    }
    for node in ast.walk(tree):
        if not isinstance(node, SCALE_NODES):
            raise ValueError("not allowed in a scale input: " + type(node).__name__)
        if isinstance(node, ast.Call) and not (
            isinstance(node.func, ast.Name)
            and node.func.id in SCALE_NAMES
            and node.func.id not in bound
        ):
            raise ValueError("not allowed in a scale input: a call of something else")
        if (
            isinstance(node, ast.Name)
            and node.id not in SCALE_NAMES
            and node.id not in bound
        ):
            raise ValueError("not allowed in a scale input: " + node.id)
    scope = {"__builtins__": {}}
    scope.update(SCALE_NAMES)
    return eval(compile(tree, "<scale input>", "eval"), scope)


def argument(source, scale):
    return scale_value(source) if scale else ast.literal_eval(source)


def close(left, right, tolerance):
    if isinstance(left, (list, tuple)) and isinstance(right, (list, tuple)):
        return len(left) == len(right) and all(
            close(a, b, tolerance) for a, b in zip(left, right)
        )
    if isinstance(left, bool) or isinstance(right, bool):
        return left == right
    if isinstance(left, (int, float)) and isinstance(right, (int, float)):
        return left == right or abs(left - right) <= tolerance
    return left == right


def _canonical_repr(value, seen=None):
    if isinstance(value, (dict, list, tuple, set, frozenset)):
        if seen is None:
            seen = set()
        obj_id = id(value)
        if obj_id in seen:
            return "<cycle:" + type(value).__name__ + ">"
        seen.add(obj_id)
        try:
            if isinstance(value, dict):
                items = sorted(
                    (_canonical_repr(k, seen), _canonical_repr(v, seen))
                    for k, v in value.items()
                )
                return "{" + ", ".join(k + ": " + v for k, v in items) + "}"
            if isinstance(value, list):
                return "[" + ", ".join(_canonical_repr(item, seen) for item in value) + "]"
            if isinstance(value, tuple):
                if len(value) == 1:
                    return "(" + _canonical_repr(value[0], seen) + ",)"
                return "(" + ", ".join(_canonical_repr(item, seen) for item in value) + ")"
            if isinstance(value, set):
                items = sorted(_canonical_repr(item, seen) for item in value)
                return "set([" + ", ".join(items) + "])"
            items = sorted(_canonical_repr(item, seen) for item in value)
            return "frozenset([" + ", ".join(items) + "])"
        finally:
            seen.remove(obj_id)
    return repr(value)


# What an unordered comparison takes as one value, not as a collection of its
# keys or letters.
WHOLE = (dict, str, bytes)


def same_elements(left, right):
    """The same elements in any order. A dict or a text is not a collection of
    its keys or letters, so each only matches its own type; which kind of
    collection holds the elements does not matter."""
    if isinstance(left, WHOLE) or isinstance(right, WHOLE):
        return type(left) is type(right) and left == right
    try:
        return sorted(map(_canonical_repr, left)) == sorted(map(_canonical_repr, right))
    except TypeError:
        return left == right


def matches(kind, result, expected):
    name = kind.get("kind", "exact")
    if name == "unordered":
        return same_elements(result, expected)
    if name == "float_within":
        return close(result, expected, kind.get("tolerance", 0.0))
    return result == expected


def canonical(kind, result):
    if kind.get("kind", "exact") == "unordered":
        if isinstance(result, WHOLE):
            return _canonical_repr(result)
        try:
            return repr(sorted(map(_canonical_repr, result)))
        except TypeError:
            return repr(result)
    return repr(result)


def saved_canonical(kind, result):
    """The form `canonical` took when older problems saved their digests, which
    did not look inside nested dicts and sets. None for a dict or a text: that
    form took it apart, so the list of its keys or letters has the same one."""
    if kind.get("kind", "exact") == "unordered":
        if isinstance(result, WHOLE):
            return None
        try:
            return repr(sorted(map(repr, result)))
        except TypeError:
            return repr(result)
    return repr(result)


def digest_of(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def report_line(nonce, case_id, status, actual=None, printed="", error=None, elapsed=0):
    return nonce + json.dumps(
        {
            "caseId": case_id,
            "status": status,
            "actual": actual,
            "printed": printed,
            "error": error,
            "elapsedMs": elapsed,
        }
    ) + "\n"


def field_bytes(nonce, cases):
    """The bytes each of a case's three texts may take, so that every case's
    report fits in the output the runner keeps."""
    longest_elapsed = 10**12
    framing = sum(
        len(report_line(nonce, case["id"], "passed", "", "", "", longest_elapsed))
        for case in cases
    )
    room = OUTPUT_BYTES - IMPORT_BYTES - framing
    return max(0, room // (3 * max(len(cases), 1)))


def main():
    with open(os.path.join(BASE, "cases.json"), encoding="utf-8") as handle:
        spec = json.load(handle)
    nonce = spec["nonce"]
    function = spec["function"]
    cases = spec["cases"]
    field_limit = field_bytes(nonce, cases)

    def emit(case_id, status, actual=None, printed="", error=None, elapsed=0):
        _OUT.write(
            report_line(
                nonce,
                case_id,
                status,
                cap_text(actual, field_limit),
                cap_text(printed, field_limit),
                cap_text(error, field_limit),
                elapsed,
            )
        )
        _OUT.flush()

    target = None
    load_error = None
    imported = io.StringIO()
    try:
        with contextlib.redirect_stdout(imported):
            import solution
        target = getattr(solution, function, None)
        if target is None:
            load_error = "NameError: " + function + " is not defined in solution.py"
    except BaseException as error:
        load_error = describe(error)
    text = cap_text(imported.getvalue(), IMPORT_BYTES)
    if text:
        _OUT.write(text if text.endswith("\n") else text + "\n")
        _OUT.flush()

    failing = False
    for case in cases:
        case_id = case["id"]
        scale = bool(case.get("scale"))
        if load_error is not None:
            emit(case_id, "error", error=load_error)
            failing = True
            continue
        try:
            arguments = [argument(source, scale) for source in case["args"]]
            call_arguments = copy.deepcopy(arguments)
        except Exception as error:
            emit(case_id, "error", error="bad arguments: " + describe(error))
            failing = True
            continue
        sink = io.StringIO()
        failure = None
        result = None
        started = time.perf_counter()
        try:
            with contextlib.redirect_stdout(sink):
                result = target(*call_arguments)
        except BaseException as error:
            failure = describe(error)
        elapsed = int((time.perf_counter() - started) * 1000)
        printed = sink.getvalue().rstrip("\r\n")
        if failure is not None:
            emit(case_id, "error", printed=printed, error=failure, elapsed=elapsed)
            failing = True
            continue
        kind = case.get("compare") or {}
        digest = case.get("digest")
        expected_source = case.get("expected")
        try:
            if scale:
                actual = digest_of(canonical(kind, result))
                saved = saved_canonical(kind, result)
                if digest is None:
                    status = "ran"
                elif digest == actual:
                    status = "passed"
                elif saved is not None and digest == digest_of(saved):
                    status = "passed"
                else:
                    status = "failed"
            else:
                if expected_source is None:
                    status = "ran"
                else:
                    expected = ast.literal_eval(expected_source)
                    status = "passed" if matches(kind, result, expected) else "failed"
                actual = repr(result)
        except Exception as error:
            emit(case_id, "error", printed=printed, error=describe(error), elapsed=elapsed)
            failing = True
            continue
        if status == "failed":
            failing = True
        emit(case_id, status, actual=actual, printed=printed, elapsed=elapsed)
    if failing:
        sys.exit(1)


main()
