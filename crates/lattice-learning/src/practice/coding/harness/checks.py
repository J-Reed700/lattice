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
MAX_IMPORT_CHARS = 16_384
MAX_FIELD_CHARS = 4_096
MAX_TOTAL_CASE_CHARS = 48_000
TRUNCATED_SUFFIX = "... [truncated]"


def cap_text(value, limit=MAX_FIELD_CHARS):
    if value is None or len(value) <= limit:
        return value
    keep = max(0, limit - len(TRUNCATED_SUFFIX))
    return value[:keep] + TRUNCATED_SUFFIX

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


def same_elements(left, right):
    if type(left) is not type(right):
        return False
    if isinstance(left, (list, tuple)):
        return sorted(_canonical_repr(item) for item in left) == sorted(
            _canonical_repr(item) for item in right
        )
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
        if isinstance(result, (list, tuple)):
            return (
                type(result).__name__
                + ":"
                + repr(sorted(_canonical_repr(item) for item in result))
            )
        return _canonical_repr(result)
    return repr(result)


def emit(
    nonce,
    case_id,
    status,
    actual=None,
    printed="",
    error=None,
    elapsed=0,
    field_limit=MAX_FIELD_CHARS,
):
    line = json.dumps(
        {
            "caseId": case_id,
            "status": status,
            "actual": cap_text(actual, field_limit),
            "printed": cap_text(printed, field_limit),
            "error": cap_text(error, field_limit),
            "elapsedMs": elapsed,
        }
    )
    _OUT.write(nonce + line + "\n")
    _OUT.flush()


def main():
    with open(os.path.join(BASE, "cases.json"), encoding="utf-8") as handle:
        spec = json.load(handle)
    nonce = spec["nonce"]
    function = spec["function"]
    cases = spec["cases"]
    field_limit = min(
        MAX_FIELD_CHARS, max(256, MAX_TOTAL_CASE_CHARS // max(len(cases), 1))
    )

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
    text = cap_text(imported.getvalue(), MAX_IMPORT_CHARS)
    if text:
        _OUT.write(text if text.endswith("\n") else text + "\n")
        _OUT.flush()

    failing = False
    for case in cases:
        case_id = case["id"]
        scale = bool(case.get("scale"))
        if load_error is not None:
            emit(nonce, case_id, "error", error=load_error, field_limit=field_limit)
            failing = True
            continue
        try:
            arguments = [argument(source, scale) for source in case["args"]]
            call_arguments = copy.deepcopy(arguments)
        except Exception as error:
            emit(
                nonce,
                case_id,
                "error",
                error="bad arguments: " + describe(error),
                field_limit=field_limit,
            )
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
        printed = cap_text(sink.getvalue().rstrip("\r\n"), field_limit)
        if failure is not None:
            emit(
                nonce,
                case_id,
                "error",
                printed=printed,
                error=failure,
                elapsed=elapsed,
                field_limit=field_limit,
            )
            failing = True
            continue
        kind = case.get("compare") or {}
        digest = case.get("digest")
        expected_source = case.get("expected")
        try:
            if scale:
                actual = hashlib.sha256(canonical(kind, result).encode("utf-8")).hexdigest()
                status = "ran" if digest is None else ("passed" if actual == digest else "failed")
            else:
                if expected_source is None:
                    status = "ran"
                else:
                    expected = ast.literal_eval(expected_source)
                    status = "passed" if matches(kind, result, expected) else "failed"
                actual = cap_text(repr(result), field_limit)
        except Exception as error:
            emit(
                nonce,
                case_id,
                "error",
                printed=printed,
                error=describe(error),
                elapsed=elapsed,
                field_limit=field_limit,
            )
            failing = True
            continue
        if status == "failed":
            failing = True
        emit(
            nonce,
            case_id,
            status,
            actual=actual,
            printed=printed,
            elapsed=elapsed,
            field_limit=field_limit,
        )
    if failing:
        sys.exit(1)


main()
