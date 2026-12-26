# Runs each case and reports what the learner's function did. It decides nothing:
# the learner's code shares this process and can reach everything in it, so the
# expected values are not here and judge.rs compares them with what is reported.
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
    sys.path.append(BASE)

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
    try:
        text = str(error)
    except Exception:
        text = ""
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


# How deep a reported value may nest: the depth literal.rs reads (its MAX_DEPTH).
MAX_DEPTH = 256
# What stands for a value no literal can spell. It matches no expected value.
OTHER = "<>"


class TooLarge(Exception):
    """The value takes more than its share of the output."""


def made_by(value, module, name):
    """Whether `value` is an instance of a class its module has loaded. No value
    can be one while the module is not, so nothing is imported to find out."""
    kind = getattr(sys.modules.get(module), name, None)
    return kind is not None and isinstance(value, kind)


def ratio(value):
    """A Fraction or a Decimal as `numerator/denominator`."""
    if made_by(value, "decimal", "Decimal"):
        if not value.is_finite():
            return float.__repr__(float(value))
        # Python refuses to write an integer longer than this, and an exponent
        # can ask for one that would fill the memory first.
        if value and abs(value.adjusted()) > sys.int_info.default_max_str_digits:
            return OTHER
    try:
        return "%d/%d" % value.as_integer_ratio()
    except ValueError:
        return OTHER


def literal(value, limit):
    """`value` as the literal judge.rs compares. A built-in's subclass is written
    as the built-in, and an object that equals a built-in as the one it equals,
    so what compares equal in Python still does. Raises TooLarge past `limit`."""
    parts = []
    size = 0
    inside = set()

    def put(text):
        nonlocal size
        size += len(text)
        if size > limit:
            raise TooLarge
        parts.append(text)

    def sequence(opening, items, closing, depth):
        put(opening)
        for index, item in enumerate(items):
            if index:
                put(", ")
            write(item, depth + 1)
        put(closing)

    def members(items, depth):
        # Python has no literal for an empty set but the call.
        items = list(items)
        if items:
            sequence("{", items, "}", depth)
        else:
            put("set()")

    def container(value, depth):
        if isinstance(value, dict):
            pairs = dict.items(value)
        elif made_by(value, "collections", "UserDict"):
            pairs = value.items()
        else:
            pairs = None
        if pairs is not None:
            put("{")
            for index, (key, item) in enumerate(pairs):
                if index:
                    put(", ")
                write(key, depth + 1)
                put(": ")
                write(item, depth + 1)
            put("}")
        elif isinstance(value, list):
            sequence("[", list.__iter__(value), "]", depth)
        elif made_by(value, "collections", "UserList"):
            sequence("[", value, "]", depth)
        elif isinstance(value, tuple):
            alone = tuple.__len__(value) == 1
            sequence("(", tuple.__iter__(value), ",)" if alone else ")", depth)
        elif isinstance(value, set):
            members(set.__iter__(value), depth)
        elif isinstance(value, frozenset):
            members(frozenset.__iter__(value), depth)
        elif made_by(value, "collections.abc", "Set"):
            members(value, depth)
        else:
            put(OTHER)

    def write(value, depth):
        if value is None or value is True or value is False:
            put(repr(value))
        elif isinstance(value, int):
            put(int.__repr__(value))
        elif isinstance(value, float):
            put(float.__repr__(value))
        elif isinstance(value, complex):
            finite = value.real - value.real == 0 and value.imag - value.imag == 0
            put(complex.__repr__(value) if finite else OTHER)
        elif isinstance(value, str):
            if len(value) > limit:
                raise TooLarge
            text = str.__repr__(value)
            # Half of a surrogate pair is no character outside Python.
            broken = any("\ud800" <= letter <= "\udfff" for letter in str.__iter__(value))
            put(OTHER if broken else text)
        elif made_by(value, "collections", "UserString"):
            write(value.data, depth)
        elif isinstance(value, (bytes, bytearray)):
            if len(value) > limit:
                raise TooLarge
            put(bytes.__repr__(bytes(memoryview(value))))
        elif made_by(value, "decimal", "Decimal") or made_by(value, "fractions", "Fraction"):
            put(ratio(value))
        elif depth >= MAX_DEPTH or id(value) in inside:
            put(OTHER)
        else:
            inside.add(id(value))
            container(value, depth)
            inside.remove(id(value))

    write(value, 0)
    text = "".join(parts)
    if encoded_size(text) > limit:
        raise TooLarge
    return text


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


def compared(kind, result):
    """The value a case is judged by. An unordered case compares elements, so
    whatever can be iterated is the list of them."""
    if kind.get("kind", "exact") != "unordered" or isinstance(result, WHOLE):
        return result
    try:
        return list(result)
    except TypeError:
        return result


def canonical(kind, result):
    if kind.get("kind", "exact") == "unordered":
        if isinstance(result, WHOLE):
            return _canonical_repr(result)
        try:
            return repr(sorted(map(_canonical_repr, result)))
        except TypeError:
            return _canonical_repr(result)
    return _canonical_repr(result)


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


def report_line(nonce, case_id, printed="", elapsed=0, **said):
    report = {"caseId": case_id, "printed": printed, "elapsedMs": elapsed}
    report.update(said)
    return nonce + json.dumps(report) + "\n"


class Budget:
    """Shares the output the runner keeps between the cases. Half of it is dealt
    out evenly: `text` bytes a case for what it printed, for how its result or
    error reads, and for the value it is judged by. The other half goes to the
    values that need more, first come first served, with what the cases before
    them did not use."""

    def __init__(self, nonce, cases):
        digest = "0" * 64
        longest = {"digest": digest, "savedDigest": digest, "elapsed": 10**12}
        framing = sum(len(report_line(nonce, case["id"], **longest)) for case in cases)
        self.left = max(0, OUTPUT_BYTES - IMPORT_BYTES - framing)
        self.cases_left = len(cases)
        self.text = self.left // (6 * max(len(cases), 1))

    def value_limit(self, printed):
        """What the value may take while this case can still show its result and
        every later case keeps its share."""
        reserved = 3 * self.text * (self.cases_left - 1) + self.text
        return max(0, self.left - reserved - encoded_size(printed))

    def spend(self, texts):
        self.left -= sum(encoded_size(text) for text in texts if text)
        self.cases_left -= 1


def _bounded_repr(value, limit):
    """Bounded `repr(value)` capped to `limit` JSON-encoded bytes without first
    materializing an unbounded string for huge containers or strings."""
    if limit < len(TRUNCATED_SUFFIX):
        return ""
    raw_cap = limit + 1
    parts = []
    size = 0
    inside = set()

    class _Cut(Exception):
        pass

    def put(text):
        nonlocal size
        parts.append(text)
        size += len(text)
        if size > raw_cap:
            raise _Cut

    def write(val, depth):
        if val is None or val is True or val is False:
            put(repr(val))
        elif isinstance(val, (int, float, complex)):
            put(repr(val))
        elif isinstance(val, str):
            if len(val) > raw_cap:
                put(repr(val[:raw_cap]))
                raise _Cut
            put(repr(val))
        elif isinstance(val, (bytes, bytearray)):
            if len(val) > raw_cap:
                put(repr(val[:raw_cap]))
                raise _Cut
            put(repr(val))
        elif depth >= MAX_DEPTH:
            put("...")
        elif type(val) is list:
            obj_id = id(val)
            if obj_id in inside:
                put("[...]")
                return
            inside.add(obj_id)
            try:
                put("[")
                for index, item in enumerate(val):
                    if index:
                        put(", ")
                    write(item, depth + 1)
                put("]")
            finally:
                inside.remove(obj_id)
        elif type(val) is tuple:
            obj_id = id(val)
            if obj_id in inside:
                put("(...)")
                return
            inside.add(obj_id)
            try:
                put("(")
                for index, item in enumerate(val):
                    if index:
                        put(", ")
                    write(item, depth + 1)
                if len(val) == 1:
                    put(",")
                put(")")
            finally:
                inside.remove(obj_id)
        elif type(val) is dict:
            obj_id = id(val)
            if obj_id in inside:
                put("{...}")
                return
            inside.add(obj_id)
            try:
                put("{")
                for index, (k, v) in enumerate(val.items()):
                    if index:
                        put(", ")
                    write(k, depth + 1)
                    put(": ")
                    write(v, depth + 1)
                put("}")
            finally:
                inside.remove(obj_id)
        elif type(val) is set:
            if not val:
                put("set()")
                return
            put("{")
            for index, item in enumerate(val):
                if index:
                    put(", ")
                write(item, depth + 1)
            put("}")
        elif type(val) is frozenset:
            if not val:
                put("frozenset()")
                return
            put("frozenset({")
            for index, item in enumerate(val):
                if index:
                    put(", ")
                write(item, depth + 1)
            put("})")
        else:
            put(repr(val))

    try:
        write(value, 0)
    except _Cut:
        return cap_text("".join(parts), limit)
    return cap_text("".join(parts), limit)


def returned(kind, result, budget, printed):
    """What a report says of the value a case returned. `actual` is how it reads,
    left out where that is the literal itself; `value` is left out where it does
    not fit."""
    try:
        value = literal(compared(kind, result), budget.value_limit(printed))
    except TooLarge:
        return {"actual": _bounded_repr(result, budget.text)}
    shown = _bounded_repr(result, max(budget.text, encoded_size(value) + 1))
    if shown == value:
        return {"value": value}
    return {"value": value, "actual": cap_text(shown, budget.text)}


def digested(kind, result):
    """What a report says of a scale case, whose result is too large to report."""
    said = {"digest": digest_of(canonical(kind, result))}
    saved = saved_canonical(kind, result)
    if saved is not None:
        said["savedDigest"] = digest_of(saved)
    return said


def main():
    with open(os.path.join(BASE, "cases.json"), encoding="utf-8") as handle:
        spec = json.load(handle)
    nonce = spec["nonce"]
    function = spec["function"]
    cases = spec["cases"]
    budget = Budget(nonce, cases)

    def emit(case_id, printed="", elapsed=0, **said):
        budget.spend([printed, said.get("value"), said.get("actual"), said.get("error")])
        _OUT.write(report_line(nonce, case_id, printed, elapsed, **said))
        _OUT.flush()

    def emit_error(case_id, error, printed="", elapsed=0):
        emit(case_id, printed, elapsed, error=cap_text(error, budget.text))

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

    for case in cases:
        case_id = case["id"]
        scale = bool(case.get("scale"))
        kind = case.get("compare") or {}
        if load_error is not None:
            emit_error(case_id, load_error)
            continue
        try:
            arguments = [argument(source, scale) for source in case["args"]]
            call_arguments = copy.deepcopy(arguments)
        except Exception as error:
            emit_error(case_id, "bad arguments: " + describe(error))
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
        printed = cap_text(sink.getvalue().rstrip("\r\n"), budget.text)
        if failure is not None:
            emit_error(case_id, failure, printed, elapsed)
            continue
        # Reading the result runs the learner's code too: a __repr__ can raise,
        # exit or print, and none of that may reach the cases after this one.
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                if scale:
                    said = digested(kind, result)
                else:
                    said = returned(kind, result, budget, printed)
        except BaseException as error:
            emit_error(case_id, describe(error), printed, elapsed)
            continue
        emit(case_id, printed, elapsed, **said)


main()
