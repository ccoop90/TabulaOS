#!/usr/bin/python3
"""The algebra of Tabula Abacus, done by SymPy.

Requests and events are one JSON object per line. Expressions are trees as `src/abacus/expr.rs`
writes them; nothing that comes in is ever run as a program. Each calculation has a process of its
own, so that one without an end can be stopped, and one that needs too much memory harms nobody.
"""
import json
import math
import os
import random
import resource
import selectors
import signal
import sys
import time

SECONDS = float(os.environ.get("TABULA_ABACUS_SECONDS", "60"))
MEMORY = 900 * 1024 * 1024  # that a calculation may have in addition
MOST_DIGITS = 1000  # Longer whole numbers are only shown as decimals.
MOST_BITS = 40000  # of a power that is worked out exactly
MOST_FACTORIAL = 3000
MOST_LIST = 2000
DIGITS = 15
DEEPEST = 400


class Wrong(Exception):
    """A calculation that cannot be done, with a sentence for the user."""


def build_names():
    """Loads SymPy, which takes a while, and everything that needs it."""
    global sp, S, TWO_PARTS, WORKS, PLAIN, UNITS, BACK
    import sympy as sp
    import sympy.integrals.laplace  # noqa: F401
    import sympy.solvers.ode  # noqa: F401
    from sympy import S
    PLAIN = {
        "sinh": sp.sinh, "cosh": sp.cosh, "tanh": sp.tanh, "asinh": sp.asinh, "acosh": sp.acosh, "atanh": sp.atanh,
        "exp": sp.exp, "ln": sp.log, "sqrt": sp.sqrt, "sign": sp.sign, "gamma": sp.gamma, "erf": sp.erf,
        "floor": sp.floor, "ceil": sp.ceiling, "re": sp.re, "im": sp.im, "conj": sp.conjugate}
    TWO_PARTS = {"=": sp.Eq, "!=": sp.Ne, "<": sp.Lt, "<=": sp.Le, ">": sp.Gt, ">=": sp.Ge}
    WORKS = {name[3:]: function for name, function in globals().items() if name.startswith("do_")}
    UNITS = units()
    BACK = {
        "log": "ln", "Abs": "abs", "ceiling": "ceil", "conjugate": "conj", "arg": "arg", "Max": "max", "Min": "min",
        "Mod": "mod", "LambertW": "lambertw", "Heaviside": "heaviside", "DiracDelta": "delta"}


# From trees to SymPy


class Reader:
    """Turns a tree into what SymPy calculates with, and does on the way what its calls ask for."""

    def __init__(self, request, real=True):
        self.values, self.functions = request.get("values", {}), request.get("functions", {})
        self.degrees = request.get("angle") == "degree"
        self.real = real
        self.symbols, self.bound, self.depth = {}, [], 0
        self.decimal = False

    def symbol(self, name):
        if name not in self.symbols:
            self.symbols[name] = sp.Symbol(name, real=True) if self.real else sp.Symbol(name)
        return self.symbols[name]

    def name_of(self, tree):
        if tree[0] != "$":
            raise Wrong("This needs the name of an unknown, such as x.")
        return self.symbol(tree[1])

    def read(self, tree):
        self.depth += 1
        if self.depth > DEEPEST:
            raise Wrong("This calls itself, or is nested too deeply.")
        try:
            return self.part(tree)
        finally:
            self.depth -= 1

    def part(self, tree):
        what, *parts = tree
        if what == "#":
            text = parts[0].replace("E", "e")
            if "." in text or "e" in text:
                # Calculated exactly, and shown as a decimal number.
                self.decimal = True
            if "e" in text and abs(int(text.split("e")[1])) > MOST_DIGITS:
                return sp.Float(text, DIGITS + 5)
            return sp.Rational(text)
        if what == "$":
            return self.name(parts[0])
        if what == "\"":
            return parts[0]
        if what == "[]":
            return self.listed([self.read(part) for part in parts])
        if what in self.functions:
            return self.own(what, parts)
        if what in WORKS:
            return WORKS[what](self, *parts)
        if what in PLAIN:
            if len(parts) != 1:
                raise Wrong(f"{what} takes one value.")
            return self.each(PLAIN[what], self.read(parts[0]))
        if what in TWO_PARTS:
            left, right = (self.read(part) for part in parts)
            if isinstance(left, sp.MatrixBase) and isinstance(right, sp.MatrixBase):
                raise Wrong("Matrices cannot be compared like this.")
            return TWO_PARTS[what](left, right)
        raise Wrong(f"{what} is not a function.")

    def name(self, name):
        if name in self.bound:
            return self.symbol(name)
        if name in ("π", "e", "i", "∞"):
            return {"π": S.Pi, "e": S.Exp1, "i": S.ImaginaryUnit, "∞": S.Infinity}[name]
        if name in self.values:
            # A stored value may have names that are running here.
            bound, self.bound = self.bound, []
            try:
                return self.read(self.values[name])
            finally:
                self.bound = bound
        return self.symbol(name)

    def own(self, name, parts):
        names, body = self.functions[name]
        if len(names) != len(parts):
            raise Wrong(f"{name} takes {len(names)} values.")
        return self.read(replaced(body, dict(zip(names, parts))))

    def running(self, tree, *names):
        """Reads something in which these names have no stored value."""
        self.bound += names
        try:
            return self.read(tree)
        finally:
            del self.bound[len(self.bound) - len(names):]

    def unknown(self, tree, name):
        """Reads an expression and the unknown in it."""
        if name[0] != "$":
            raise Wrong("This needs the name of an unknown, such as x.")
        return self.running(tree, name[1]), self.symbol(name[1])

    @staticmethod
    def listed(parts):
        """A list, or a matrix if all of its parts are rows of the same length."""
        rows = [part for part in parts if isinstance(part, tuple)]
        if rows and len(rows) == len(parts) and len({len(row) for row in rows}) == 1 and rows[0] and not any(
                isinstance(cell, (tuple, sp.MatrixBase)) for row in rows for cell in row):
            return sp.ImmutableMatrix(rows)
        return tuple(parts)

    def each(self, function, value):
        """Lists are worked out value by value."""
        if isinstance(value, tuple):
            return tuple(self.each(function, one) for one in value)
        if isinstance(value, sp.MatrixBase):
            return value.applyfunc(function)
        return function(value)

    def both(self, function, left, right):
        if isinstance(left, tuple) or isinstance(right, tuple):
            if not isinstance(left, tuple):
                left = (left,) * len(right)
            if not isinstance(right, tuple):
                right = (right,) * len(left)
            if len(left) != len(right):
                raise Wrong("The lists are not equally long.")
            return tuple(self.both(function, a, b) for a, b in zip(left, right))
        return function(left, right)


def replaced(tree, values):
    if tree[0] == "$":
        return values.get(tree[1], tree)
    if tree[0] in ("#", "\""):
        return tree
    return [tree[0], *(replaced(part, values) for part in tree[1:])]


def is_statement(value):
    """Whether something is true or false. SymPy counts names among these too."""
    return isinstance(value, sp.logic.boolalg.Boolean) and not isinstance(value, sp.Expr)


def plain(value, what="This"):
    """A single value, or a sentence about why there is none."""
    if isinstance(value, (tuple, str, sp.MatrixBase)) or is_statement(value):
        raise Wrong(f"{what} needs a number or an expression.")
    return value


def whole(value, what, least=0, most=MOST_LIST):
    if not getattr(value, "is_Integer", False) or not least <= value <= most:
        raise Wrong(f"{what} has to be a whole number from {least} to {most}.")
    return int(value)


def matrix(value):
    if isinstance(value, tuple) and value and not any(isinstance(one, (tuple, str)) for one in value):
        return sp.ImmutableMatrix([value])
    if not isinstance(value, sp.MatrixBase):
        raise Wrong("This needs a matrix, such as [1,2;3,4].")
    return value


def square(value):
    value = matrix(value)
    if value.rows != value.cols:
        raise Wrong("This needs as many rows as columns.")
    return value


def flat(value):
    """The numbers of a list, a vector or a matrix."""
    if isinstance(value, sp.MatrixBase):
        return list(value)
    if isinstance(value, tuple):
        return [plain(one) for one in value]
    raise Wrong("This needs a list, such as {1,2,3}.")


# What the calls do. The name after do_ is the one of the catalog, or the sign of the operator.


def joined(function):
    def work(reader, left, right):
        return combine(reader, function, reader.read(left), reader.read(right))
    return work


def combine(reader, function, left, right):
    if is_statement(left) or is_statement(right):
        # An equation is changed on both sides: (2x=4)/2.
        if isinstance(left, sp.Eq) and not is_statement(right):
            return sp.Eq(function(left.lhs, right), function(left.rhs, right))
        raise Wrong("Only equations can be calculated with, and only with a number on the right.")
    if isinstance(left, sp.MatrixBase) or isinstance(right, sp.MatrixBase):
        try:
            return function(left, right)
        except (sp.matrices.exceptions.ShapeError, TypeError) as error:
            raise Wrong("The sizes of these do not fit together.") from error
    return reader.both(function, left, right)


def power(base, exponent):
    if isinstance(base, sp.MatrixBase):
        if not getattr(exponent, "is_Integer", False) or abs(exponent) > MOST_LIST:
            raise Wrong("A matrix needs a whole number as its power.")
        if exponent < 0:
            return inverse(base) ** -exponent
        return square(base) ** exponent
    if exponent == S.NegativeOne and base == 0:
        raise Wrong("Divided by 0.")
    if base.is_Rational and exponent.is_Rational and base not in (0, 1, -1):
        size = max(abs(base.p).bit_length(), base.q.bit_length())
        if size * abs(exponent) > MOST_BITS:
            value = sp.Float(base, DIGITS + 5) ** exponent
            if not value.is_finite:
                raise Wrong("The result is too large.")
            return value
    return base ** exponent


def divided(left, right):
    if isinstance(right, sp.MatrixBase):
        return left * inverse(right)
    if right == 0:
        raise Wrong("Divided by 0.")
    return left / right


def operators():
    return {
        "+": joined(lambda a, b: a + b), "-": joined(lambda a, b: a - b), "*": joined(lambda a, b: a * b),
        "/": joined(divided), "^": joined(power)}


def work_neg(reader, value):
    return reader.each(lambda one: -one, reader.read(value))


def work_factorial(reader, value):
    def one(value):
        if value.is_Integer and value > MOST_FACTORIAL:
            return sp.gamma(sp.Float(value + 1, DIGITS + 5))
        if value.is_Integer and value < 0:
            raise Wrong("Numbers below 0 have no factorial.")
        # That of a half is one of the gamma function.
        return sp.factorial(value) if value.is_Integer or not value.is_number else sp.gamma(value + 1)
    return reader.each(one, reader.read(value))


def work_degree(reader, value):
    value = reader.read(value)
    return value if reader.degrees else value * S.Pi / 180


def work_and(reader, *parts):
    return sp.And(*(reader.read(part) for part in parts))


def work_or(reader, *parts):
    return sp.Or(*(reader.read(part) for part in parts))


def work_not(reader, part):
    return sp.Not(reader.read(part))


def work_with(reader, inner, condition):
    """x^2|x=3"""
    given = []

    def collect(tree):
        if tree[0] == "and":
            for part in tree[1:]:
                collect(part)
        elif tree[0] == "=" and tree[1][0] == "$":
            given.append((tree[1][1], tree[2]))
        elif tree[0] in ("<", "<=", ">", ">="):
            given.append((None, tree))
        else:
            raise Wrong("After | come values such as x=3, or conditions such as x>0.")
    collect(condition)
    values = [(name, reader.read(value)) for name, value in given if name]
    limits = [value for name, value in given if not name]
    names = [name for name, _ in values]
    result = reader.running(inner, *names, *(name for limit in limits for name in names_in(limit)))
    for name, value in values:
        result = put_in(result, reader.symbol(name), plain(value))
    if limits:
        result = reader.each(lambda one: under(reader, one, limits), result)
    return result


def under(reader, value, limits):
    """Takes solutions only where the limits hold, and roots of x^2 as x where x is above 0."""
    conditions = [reader.running(limit, *names_in(limit)) for limit in limits]
    if isinstance(value, sp.Or):
        kept = [part for part in value.args if holds(part, conditions) is not False]
        return sp.Or(*kept)
    if isinstance(value, sp.Eq):
        return S.false if holds(value, conditions) is False else value
    swaps = {}
    for condition in conditions:
        above = condition.lhs - condition.rhs if isinstance(condition, (sp.Gt, sp.Ge)) else condition.rhs - condition.lhs
        names = above.free_symbols
        if len(names) == 1:
            name = names.pop()
            if above == name or (above - name).is_negative or above.subs(name, 0).is_negative:
                swaps[name] = sp.Symbol(name.name, positive=True)
            elif above == -name:
                swaps[name] = sp.Symbol(name.name, negative=True)
    return sp.simplify(value.subs(swaps)).subs({new: old for old, new in swaps.items()})


def holds(equation, conditions):
    if not isinstance(equation, sp.Eq):
        return None
    for condition in conditions:
        found = condition.subs(equation.lhs, equation.rhs)
        if found is S.false or found is False:
            return False
    return None


def names_in(tree):
    if tree[0] == "$":
        return [tree[1]] if tree[1] not in ("π", "e", "i", "∞") else []
    if tree[0] in ("#", "\""):
        return []
    return [name for part in tree[1:] for name in names_in(part)]


def put_in(value, name, new):
    if isinstance(value, tuple):
        return tuple(put_in(one, name, new) for one in value)
    if isinstance(value, str):
        return value
    result = value.subs(name, new)
    if result in (S.ComplexInfinity, S.NaN):
        raise Wrong("There is no value there.")
    return result


def angle_function(function):
    def work(reader, value):
        def one(value):
            return function(value * S.Pi / 180 if reader.degrees and not marked else value)
        # sin(30°) means degrees in both modes.
        marked = value[0] == "°" and not reader.degrees
        return reader.each(one, reader.read(value))
    return work


def inverse_angle(function):
    def work(reader, value):
        return reader.each(lambda one: function(one) * (180 / S.Pi if reader.degrees else 1), reader.read(value))
    return work


def do_log(reader, value, base=None):
    value = reader.read(value)
    return reader.each(lambda one: sp.log(one, 10 if base is None else plain(reader.read(base))), value)


def do_root(reader, value, count):
    count = plain(reader.read(count))

    def one(value):
        if value.is_real and value.is_negative and count.is_Integer and count % 2:
            return -((-value) ** (1 / count))
        return value ** (1 / count)
    return reader.each(one, reader.read(value))


def do_point(reader, *parts):
    return tuple(reader.read(part) for part in parts)


# Algebra


def equation(value):
    """What has to be 0."""
    if isinstance(value, sp.Eq):
        return value.lhs - value.rhs
    if value is S.false or value is S.true:
        return value
    return plain(value, "An equation")


def solutions(reader, problem, unknown, complex_too):
    if problem[0] == "and":
        problem = ["[]", *problem[1:]]
    if problem[0] == "[]":
        return system(reader, problem[1:], unknown)
    problem, name = reader.unknown(problem, unknown)
    if problem is S.true:
        raise Wrong("Every value is a solution.")
    if problem is S.false:
        return S.false
    if isinstance(problem, sp.core.relational.Relational) and not isinstance(problem, sp.Eq):
        found = sp.solveset(problem, name, S.Reals)
        if isinstance(found, sp.ConditionSet):
            raise Wrong("No way to solve this was found.")
        return found.as_relational(name)
    left = equation(problem)
    if name not in left.free_symbols:
        raise Wrong(f"{name} is not in the equation.")
    found = sp.solve(left, name)
    if not complex_too:
        kept = []
        for one in found:
            if one.is_real is False or one.is_number and abs(sp.im(one.evalf(30))) > 1e-20:
                continue
            kept.append(sp.re(one.evalf(DIGITS + 5)) if one.is_number and one.has(S.ImaginaryUnit) and one.is_real is None else one)
        found = kept
        if left.is_number is False and left.has(sp.sin, sp.cos, sp.tan) and not left.free_symbols - {name}:
            return repeating(left, name) or sp.Or(*(sp.Eq(name, one) for one in found))
    return sp.Or(*(sp.Eq(name, one, evaluate=False) for one in sorted(found, key=order)))


def order(value):
    number = value.evalf() if value.is_number else None
    return (0, float(sp.re(number)), float(sp.im(number))) if number is not None and number.is_number else (1, 0, 0)


def repeating(left, name):
    """Equations with sines have a solution in every turn, which a whole number n counts."""
    found = sp.solveset(left, name, S.Reals)
    parts = found.args if isinstance(found, sp.Union) else (found,)
    if not parts or not all(isinstance(part, sp.ImageSet) and len(part.lamda.variables) == 1 for part in parts):
        return None
    count = sp.Symbol("n", integer=True)
    return sp.Or(*(sp.Eq(name, sp.expand(part.lamda(count)), evaluate=False) for part in parts))


def system(reader, problems, unknowns):
    if unknowns[0] != "[]":
        unknowns = ["[]", unknowns]
    names = [reader.name_of(one) for one in unknowns[1:]]
    left = [equation(reader.running(one, *(name.name for name in names))) for one in problems]
    if S.false in left:
        return S.false
    found = sp.solve([one for one in left if one is not S.true], names, dict=True)
    groups = []
    for one in found:
        if any(value.is_real is False for value in one.values()):
            continue
        groups.append(sp.And(*(sp.Eq(name, one[name], evaluate=False) for name in names if name in one), evaluate=False))
    return sp.Or(*groups, evaluate=False) if groups else S.false


def do_solve(reader, problem, unknown):
    return solutions(reader, problem, unknown, False)


def do_csolve(reader, problem, unknown):
    # Roots of numbers below 0 are not taken apart while x is real.
    other = Reader({"values": reader.values, "functions": reader.functions, "angle": "degree" if reader.degrees else ""}, real=False)
    found = solutions(other, problem, unknown, True)
    reader.decimal |= other.decimal
    return found


def do_zeros(reader, value, unknown):
    found = solutions(reader, value, unknown, False)
    if found is S.false:
        return ()
    parts = found.args if isinstance(found, sp.Or) else (found,)
    return tuple(part.rhs for part in parts)


def do_nsolve(reader, problem, unknown, near=None):
    problem, name = reader.unknown(problem, unknown)
    left = equation(problem)
    starts = [plain(reader.read(near))] if near is not None else [0.5, -0.5, 2, -2, 10, -10, 100, -100]
    for start in starts:
        try:
            value = sp.nsolve(left, name, start)
        except (ValueError, TypeError, ZeroDivisionError, OverflowError):
            continue
        if abs(sp.im(value)) < 1e-12:
            reader.decimal = True
            return sp.Eq(name, sp.re(value), evaluate=False)
    raise Wrong("No solution was found. Give a value near it as the third part.")


def one_part(function):
    def work(reader, value):
        return reader.each(lambda one: function(one) if not isinstance(one, sp.Eq) else sp.Eq(
            function(one.lhs), function(one.rhs), evaluate=False), reader.read(value))
    return work


def do_factor(reader, value):
    value = reader.read(value)

    def one(value):
        if value.is_Rational and value not in (0, 1, -1):
            if max(abs(value.p), value.q) > 10 ** 60:
                raise Wrong("This number is too long to be taken apart.")
            return Shown(factors(value))
        return sp.factor(value)
    return reader.each(one, value)


def factors(value):
    """A number as the product of its prime factors, as a tree."""
    def product(number):
        parts = [["#", str(prime)] if times == 1 else ["^", ["#", str(prime)], ["#", str(times)]]
                 for prime, times in sorted(sp.factorint(number).items())]
        tree = parts[0] if parts else ["#", "1"]
        for part in parts[1:]:
            tree = ["*", tree, part]
        return tree
    tree = product(abs(value.p))
    if value.q != 1:
        tree = ["/", tree, product(value.q)]
    return ["neg", tree] if value < 0 else tree


class Shown(tuple):
    """A tree that is shown as it is, because SymPy would work it out again."""

    def __new__(cls, tree):
        return super().__new__(cls, (json.dumps(tree),))

    @property
    def tree(self):
        return json.loads(self[0])


def do_cfactor(reader, value, unknown=None):
    value = plain(reader.read(value))
    names = sorted(value.free_symbols, key=str)
    name = reader.name_of(unknown) if unknown else names[0] if names else None
    if name is None:
        return do_factor(reader, ["#", str(value)])
    poly = sp.Poly(value, name)
    found = sp.roots(poly)
    if sum(found.values()) != poly.degree():
        return sp.factor(value, extension=S.ImaginaryUnit)
    return sp.Mul(poly.LC(), *((name - root) ** times for root, times in found.items()))


def do_collect(reader, value, unknown):
    value, name = reader.unknown(value, unknown)
    return sp.collect(sp.expand(value), name)


def do_partfrac(reader, value, unknown=None):
    value = plain(reader.read(value))
    return sp.apart(value, reader.name_of(unknown)) if unknown else sp.apart(value)


def do_polyquo(reader, left, right, unknown):
    (left, name), (right, _) = reader.unknown(left, unknown), reader.unknown(right, unknown)
    return sp.quo(left, right, name)


def do_polyrem(reader, left, right, unknown):
    (left, name), (right, _) = reader.unknown(left, unknown), reader.unknown(right, unknown)
    return sp.rem(left, right, name)


def do_when(reader, condition, yes, no=None):
    condition = reader.read(condition)
    pieces = [(plain(reader.read(yes)), condition)]
    pieces.append((plain(reader.read(no)) if no else S.NaN, True))
    return sp.Piecewise(*pieces)


# Calculus


def do_diff(reader, value, unknown, times=None):
    value, name = reader.unknown(value, unknown)
    times = whole(reader.read(times), "The number of derivatives", 0, 50) if times else 1
    return reader.each(lambda one: sp.diff(one, name, times), value)


def do_integrate(reader, value, unknown, start=None, end=None):
    value, name = reader.unknown(value, unknown)
    if start is None:
        return reader.each(lambda one: sp.integrate(one, name), value)
    if end is None:
        raise Wrong("An integral has two limits or none.")
    start, end = plain(reader.read(start)), plain(reader.read(end))
    return reader.each(lambda one: sp.integrate(one, (name, start, end)), value)


def do_nint(reader, value, unknown, start, end):
    value, name = reader.unknown(value, unknown)
    reader.decimal = True
    return sp.Integral(plain(value), (name, plain(reader.read(start)), plain(reader.read(end)))).evalf(DIGITS + 3)


def do_limit(reader, value, unknown, place, side=None):
    value, name = reader.unknown(value, unknown)
    place = plain(reader.read(place))
    if side is not None:
        return sp.limit(value, name, place, "+" if plain(reader.read(side)) > 0 else "-")
    if place.is_infinite:
        return sp.limit(value, name, place)
    above, below = sp.limit(value, name, place, "+"), sp.limit(value, name, place, "-")
    if sp.simplify(above - below) != 0 and above != below:
        raise Wrong("It is not the same from both sides, so there is no limit.")
    return above


def series(function, whole_list):
    def work(reader, value, unknown=None, start=None, end=None):
        if unknown is None:
            return whole_list(flat(reader.read(value)))
        if end is None:
            raise Wrong("This needs the first and the last value too.")
        value, name = reader.unknown(value, unknown)
        # Only whole numbers run.
        count = sp.Symbol(name.name, integer=True)
        limits = (count, plain(reader.read(start)), plain(reader.read(end)))
        return function(value.subs(name, count), limits).doit().subs(count, name)
    return work


def do_taylor(reader, value, unknown, order, around=None):
    value, name = reader.unknown(value, unknown)
    order = whole(reader.read(order), "The order", 0, 60)
    around = plain(reader.read(around)) if around else S.Zero
    return sp.series(value, name, around, order + 1).removeO()


def do_tangent(reader, value, unknown, place):
    value, name = reader.unknown(value, unknown)
    place = plain(reader.read(place))
    return sp.Eq(sp.Symbol("y", real=True), sp.expand(sp.diff(value, name).subs(name, place) * (name - place) + value.subs(name, place)))


def do_arclen(reader, value, unknown, start, end):
    value, name = reader.unknown(value, unknown)
    return sp.integrate(sp.simplify(sp.sqrt(1 + sp.diff(value, name) ** 2)),
                        (name, plain(reader.read(start)), plain(reader.read(end))))


def do_desolve(reader, problem, unknown, wanted):
    name, function = reader.name_of(unknown), wanted[1] if wanted[0] == "$" else None
    if function is None:
        raise Wrong("The third part is the name of the function, such as y.")
    curve = sp.Function(function)
    conditions, main = {}, []

    def split(tree):
        if tree[0] == "and":
            for part in tree[1:]:
                split(part)
        elif tree[0] == "=" and given(tree[1]):
            primes, place = given(tree[1])
            at = reader.read(place)
            conditions[curve(at) if not primes else curve(name).diff(name, primes).subs(name, at)] = plain(reader.read(tree[2]))
        else:
            main.append(tree)

    def given(tree):
        # y(0) is y times 0 for the reader, who does not know that y is a function here.
        if tree[0] == "*" and len(tree) == 3 and tree[1][0] == "$" and tree[1][1].rstrip("'") == function:
            return tree[1][1].count("'"), tree[2]
        if tree[0].rstrip("'") == function and len(tree) == 2:
            return tree[0].count("'"), tree[1]
        return None
    split(problem)
    if len(main) != 1:
        raise Wrong("This needs one equation, and after it conditions such as y(0)=1.")
    names = [function + "'" * count for count in range(6)]
    left = equation(reader.running(main[0], name.name, *names))
    left = left.subs({reader.symbol(text): curve(name).diff(name, count) if count else curve(name) for count, text in enumerate(names)})
    found = sp.dsolve(left, curve(name), ics=conditions or None)
    y = sp.Symbol(function, real=True)

    def shown(one):
        constants = {sp.Symbol(f"C{count}"): sp.Symbol(f"c{count}", real=True) for count in range(1, 10)}
        return one.subs(curve(name), y).subs(constants)
    if isinstance(found, list):
        return sp.Or(*(shown(one) for one in found))
    return shown(found)


def do_laplace(reader, value, time_name, other):
    value, name = reader.unknown(value, time_name)
    early, late = sp.Symbol(name.name, positive=True), sp.Symbol(reader.name_of(other).name)
    return sp.laplace_transform(value.subs(name, early), early, late, noconds=True).subs(late, reader.symbol(late.name))


def do_ilaplace(reader, value, other, time_name):
    value, name = reader.unknown(value, other)
    early, late = sp.Symbol(reader.name_of(time_name).name, positive=True), sp.Symbol(name.name)
    return sp.inverse_laplace_transform(value.subs(name, late), late, early).subs(early, reader.symbol(early.name))


def extreme(sign):
    def work(reader, value, unknown, start=None, end=None):
        value, name = reader.unknown(value, unknown)
        value = plain(value)
        start = plain(reader.read(start)) if start else S.NegativeInfinity
        end = plain(reader.read(end)) if end else S.Infinity
        places = [one for one in sp.solve(sp.diff(value, name), name) if one.is_real is not False and start <= one <= end]
        places += [one for one in (start, end) if one.is_finite]
        edges = [sp.limit(value, name, one, "+" if one == start else "-") for one in (start, end) if not one.is_finite]
        if not places:
            raise Wrong("There is none.")
        heights = [(sp.N(value.subs(name, one)) * sign, one) for one in places]
        best = max(height for height, _ in heights)
        if any((edge * sign).is_infinite and edge * sign > 0 or edge.is_finite and sp.N(edge) * sign > best for edge in edges):
            raise Wrong("There is none: it goes on without end.")
        return sp.Or(*(sp.Eq(name, one, evaluate=False) for height, one in heights if abs(height - best) < 1e-12))
    return work


# Numbers


def do_abs(reader, value):
    value = reader.read(value)
    return value.norm() if isinstance(value, sp.MatrixBase) and 1 in value.shape else reader.each(sp.Abs, value)


def do_round(reader, value, digits=None):
    digits = whole(reader.read(digits), "The number of digits", -30, 30) if digits else 0
    scale = S(10) ** digits

    def one(value):
        if not value.is_number:
            raise Wrong("Only numbers can be rounded.")
        sign = -1 if value < 0 else 1
        return sign * sp.floor(abs(value) * scale + S.Half) / scale
    return reader.each(one, reader.read(value))


def pairwise(function):
    def work(reader, left, right):
        return reader.both(function, reader.read(left), reader.read(right))
    return work


def rest(left, right):
    return left if right == 0 else sp.Mod(left, right)


def among(function):
    def work(reader, *parts):
        values = [reader.read(part) for part in parts]
        values = flat(values[0]) if len(values) == 1 else values
        if not values:
            raise Wrong("The list is empty.")
        return function(*values)
    return work


def integers(function):
    def work(reader, *parts):
        values = [reader.read(part) for part in parts]
        if all(getattr(value, "is_Integer", False) for value in values):
            return function(*(int(value) for value in values))
        if any(isinstance(value, (tuple, str, sp.MatrixBase)) or value.is_number for value in values):
            raise Wrong("This needs whole numbers.")
        return function(*values)
    return work


def do_isprime(reader, value):
    return S.true if sp.isprime(whole(reader.read(value), "The number", -10 ** 300, 10 ** 300)) else S.false


def do_nextprime(reader, value):
    return S(sp.nextprime(whole(reader.read(value), "The number", -10 ** 200, 10 ** 200)))


def do_divisors(reader, value):
    found = sp.divisors(whole(reader.read(value), "The number", 1, 10 ** 30), generator=True)
    return tuple(sorted(S(one) for _, one in zip(range(MOST_LIST), found)))


def do_exact(reader, value):
    value = reader.each(lambda one: sp.nsimplify(one, rational=True), reader.read(value))
    reader.decimal = False
    return value


def do_approx(reader, value):
    value = reader.read(value)
    reader.decimal = True
    return value


def based(name, letters):
    def work(reader, value):
        return ("0" + name if name else "") + format(whole(reader.read(value), "The number", -10 ** 300, 10 ** 300), letters)
    return work


# Matrices


def inverse(value):
    value = square(value)
    if value.det() == 0:
        raise Wrong("This matrix has no inverse.")
    return value.inv()


def do_rref(reader, value):
    return matrix(reader.read(value)).rref()[0]


def do_eigenvals(reader, value):
    found = square(reader.read(value)).eigenvals()
    return tuple(sorted((one for one, times in found.items() for _ in range(times)), key=order))


def do_eigenvecs(reader, value):
    found = square(reader.read(value)).eigenvects()
    columns = [vector for _, _, vectors in sorted(found, key=lambda one: order(one[0])) for vector in vectors]
    return sp.ImmutableMatrix(sp.Matrix.hstack(*columns))


def do_charpoly(reader, value, unknown):
    return square(reader.read(value)).charpoly(reader.name_of(unknown)).as_expr()


def do_identity(reader, value):
    return sp.ImmutableMatrix(sp.eye(whole(reader.read(value), "The size", 1, 50)))


def do_dot(reader, left, right):
    left, right = flat(reader.read(left)), flat(reader.read(right))
    if len(left) != len(right):
        raise Wrong("The vectors are not equally long.")
    return sp.Add(*(a * b for a, b in zip(left, right)))


def do_cross(reader, left, right):
    left, right = (sp.Matrix(flat(reader.read(part))) for part in (left, right))
    if left.rows != 3 or right.rows != 3:
        raise Wrong("Both vectors need three parts.")
    return tuple(left.cross(right))


def do_norm(reader, value):
    return sp.sqrt(sp.Add(*(sp.Abs(one) ** 2 for one in flat(reader.read(value)))))


# Lists


def do_seq(reader, value, unknown, start, end, step=None):
    name = reader.name_of(unknown)
    start, end = plain(reader.read(start)), plain(reader.read(end))
    step = plain(reader.read(step)) if step else S.One
    if step == 0 or not all(one.is_number and one.is_finite for one in (start, end, step)):
        raise Wrong("The limits have to be numbers.")
    count = int(sp.floor((end - start) / step)) + 1
    if count > MOST_LIST:
        raise Wrong(f"A list has at most {MOST_LIST} values.")
    value = reader.running(value, name.name)
    return tuple(put_in(value, name, start + step * place) for place in range(max(0, count)))


def do_sort(reader, value):
    values = flat(reader.read(value))
    if not all(one.is_number for one in values):
        raise Wrong("Only numbers can be sorted.")
    return tuple(sorted(values, key=lambda one: float(one)))


def do_length(reader, value):
    value = reader.read(value)
    return S(len(value)) if isinstance(value, tuple) else S(len(flat(value)))


def do_cumsum(reader, value):
    values, total = [], S.Zero
    for one in flat(reader.read(value)):
        total += one
        values.append(total)
    return tuple(values)


def about(function, least=1):
    def work(reader, value):
        values = flat(reader.read(value))
        if len(values) < least:
            raise Wrong(f"This needs at least {least} values.")
        return function(values)
    return work


def mean(values):
    return sp.Add(*values) / len(values)


def median(values):
    values = sorted(values, key=lambda one: float(one))
    half = len(values) // 2
    return values[half] if len(values) % 2 else (values[half - 1] + values[half]) / 2


def variance(values):
    middle = mean(values)
    return sp.Add(*((one - middle) ** 2 for one in values)) / (len(values) - 1)


# Chance


def numbers(reader, *parts):
    values = [plain(reader.read(part)) if part is not None else None for part in parts]
    if any(value is not None and not value.is_number for value in values):
        raise Wrong("This needs numbers.")
    reader.decimal = True
    return values


def do_rand(reader):
    reader.decimal = True
    return sp.Float(random.random())


def do_randint(reader, start, end):
    start, end = (whole(reader.read(part), "The limit", -10 ** 15, 10 ** 15) for part in (start, end))
    return S(random.randint(min(start, end), max(start, end)))


def normal(reader, middle, spread):
    middle, spread = numbers(reader, middle, spread)
    middle, spread = S.Zero if middle is None else middle, S.One if spread is None else spread
    if not spread > 0:
        raise Wrong("The deviation has to be above 0.")
    return middle, spread


def do_normpdf(reader, value, middle=None, spread=None):
    (value,), (middle, spread) = numbers(reader, value), normal(reader, middle, spread)
    return sp.exp(-((value - middle) / spread) ** 2 / 2) / (spread * sp.sqrt(2 * S.Pi))


def do_normcdf(reader, start, end, middle=None, spread=None):
    (start, end), (middle, spread) = numbers(reader, start, end), normal(reader, middle, spread)
    return (sp.erf((end - middle) / spread / sp.sqrt(2)) - sp.erf((start - middle) / spread / sp.sqrt(2))) / 2


def do_invnorm(reader, area, middle=None, spread=None):
    (area,), (middle, spread) = numbers(reader, area), normal(reader, middle, spread)
    if not 0 < area < 1:
        raise Wrong("The area has to be between 0 and 1.")
    return middle + spread * sp.sqrt(2) * sp.erfinv(2 * area - 1).evalf(DIGITS + 5)


def between(below):
    """The chance between two values, from the chance below one."""
    def work(reader, start, end, freedom):
        start, end, freedom = numbers(reader, start, end, freedom)
        if not freedom > 0:
            raise Wrong("The degrees of freedom have to be above 0.")
        import mpmath
        with mpmath.workdps(DIGITS + 10):
            return sp.Float(below(mpmath, start, freedom, end), DIGITS + 5)
    return work


def student(mp, start, freedom, end):
    v = mp.mpf(str(sp.N(freedom, 25)))

    def below(t):
        if t.is_infinite:
            return mp.mpf(t > 0)
        t = mp.mpf(str(sp.N(t, 25)))
        half = mp.betainc(v / 2, mp.mpf(1) / 2, 0, v / (v + t * t), regularized=True) / 2
        return 1 - half if t > 0 else half
    return str(below(end) - below(start))


def squares(mp, start, freedom, end):
    v = mp.mpf(str(sp.N(freedom, 25)))

    def below(x):
        if x.is_infinite:
            return mp.mpf(x > 0)
        return mp.gammainc(v / 2, 0, mp.mpf(str(sp.N(max(x, 0), 25))) / 2, regularized=True)
    return str(below(end) - below(start))


def binomial(upto):
    def work(reader, count, chance, wins):
        count, wins = whole(reader.read(count), "n", 0, 100000), whole(reader.read(wins), "k", -1, 100000)
        chance, = numbers(reader, chance)
        if not 0 <= chance <= 1:
            raise Wrong("p has to be between 0 and 1.")
        chance = sp.N(chance, DIGITS + 10)
        return added(lambda k: sp.binomial(count, k) * chance ** k * (1 - chance) ** (count - k), min(wins, count) if upto else wins, upto)
    return work


def poisson(upto):
    def work(reader, middle, wins):
        middle, = numbers(reader, middle)
        wins = whole(reader.read(wins), "k", -1, 20000)
        if not middle > 0:
            raise Wrong("The mean has to be above 0.")
        middle = sp.N(middle, DIGITS + 10)
        return added(lambda k: sp.exp(-middle) * middle ** k / sp.factorial(k), wins, upto)
    return work


def added(one, last, upto):
    if last < 0:
        return S.Zero
    return sp.Add(*(one(k) for k in range(last + 1))) if upto else one(last)


# Money: payments at the end of each month


def money(reader, *parts):
    return [S.Zero if value is None else value for value in numbers(reader, *parts)]


def growth(rate):
    return rate / 1200


def do_tvmpmt(reader, count, rate, now, later=None):
    count, rate, now, later = money(reader, count, rate, now, later)
    i = growth(rate)
    return -(now + later) / count if i == 0 else -(now * (1 + i) ** count + later) * i / ((1 + i) ** count - 1)


def do_tvmpv(reader, count, rate, payment, later=None):
    count, rate, payment, later = money(reader, count, rate, payment, later)
    i = growth(rate)
    return -later - payment * count if i == 0 else -(later + payment * ((1 + i) ** count - 1) / i) / (1 + i) ** count


def do_tvmfv(reader, count, rate, now, payment):
    count, rate, now, payment = money(reader, count, rate, now, payment)
    i = growth(rate)
    return -now - payment * count if i == 0 else -now * (1 + i) ** count - payment * ((1 + i) ** count - 1) / i


def do_tvmn(reader, rate, now, payment, later=None):
    rate, now, payment, later = money(reader, rate, now, payment, later)
    i = growth(rate)
    if i == 0:
        return divided(-(now + later), payment)
    part = divided(payment - later * i, payment + now * i)
    if not part > 0:
        raise Wrong("It is never paid back like this.")
    return sp.log(part) / sp.log(1 + i)


def do_tvmrate(reader, count, now, payment, later=None):
    count, now, payment, later = (float(one) for one in money(reader, count, now, payment, later))

    def rest_of(i):
        if abs(i) < 1e-12:
            return now + payment * count + later
        return now * (1 + i) ** count + payment * ((1 + i) ** count - 1) / i + later
    low, high = -0.5, 1.0
    steps = [low + (high - low) * place / 3000 for place in range(3001)]
    for a, b in zip(steps, steps[1:]):
        if rest_of(a) * rest_of(b) <= 0:
            for _ in range(200):
                middle = (a + b) / 2
                a, b = (a, middle) if rest_of(a) * rest_of(middle) <= 0 else (middle, b)
            return sp.Float((a + b) / 2 * 1200)
    raise Wrong("No rate fits these numbers.")


# Units


def units():
    """How much of the basic units each unit is, and of which."""
    r = sp.Rational
    length, mass, duration = (1, 0, 0, 0, 0, 0), (0, 1, 0, 0, 0, 0), (0, 0, 1, 0, 0, 0)
    area, volume = (2, 0, 0, 0, 0, 0), (3, 0, 0, 0, 0, 0)
    force, energy, watt = (1, 1, -2, 0, 0, 0), (2, 1, -2, 0, 0, 0), (2, 1, -3, 0, 0, 0)
    press, angle, data = (-1, 1, -2, 0, 0, 0), (0, 0, 0, 0, 1, 0), (0, 0, 0, 0, 0, 1)
    foot, pound = r("0.3048"), r("0.45359237")
    table = {
        length: {"m": 1, "km": 1000, "dm": r("0.1"), "cm": r("0.01"), "mm": r("0.001"), "um": r(1, 10 ** 6), "nm": r(1, 10 ** 9),
                 "inch": foot / 12, "ft": foot, "yd": 3 * foot, "mi": 5280 * foot, "nmi": 1852,
                 "au": 149597870700, "ly": 9460730472580800},
        mass: {"kg": 1, "g": r("0.001"), "mg": r(1, 10 ** 6), "t": 1000, "lb": pound, "oz": pound / 16, "ton": 2000 * pound, "stone": 14 * pound},
        duration: {"s": 1, "ms": r("0.001"), "minute": 60, "h": 3600, "day": 86400, "week": 604800, "year": r("31557600")},
        area: {"ha": 10000, "acre": 43560 * foot ** 2},
        volume: {"l": r("0.001"), "ml": r(1, 10 ** 6), "gal": 231 * (foot / 12) ** 3, "qt": 231 * (foot / 12) ** 3 / 4,
                 "pt": 231 * (foot / 12) ** 3 / 8, "cup": 231 * (foot / 12) ** 3 / 16, "floz": 231 * (foot / 12) ** 3 / 128,
                 "tbsp": 231 * (foot / 12) ** 3 / 256, "tsp": 231 * (foot / 12) ** 3 / 768},
        (1, 0, -1, 0, 0, 0): {"kmh": r(1000, 3600), "mph": 5280 * foot / 3600, "knot": r(1852, 3600)},
        force: {"N": 1, "kN": 1000, "lbf": pound * r("9.80665")},
        energy: {"J": 1, "kJ": 1000, "MJ": 10 ** 6, "cal": r("4.184"), "kcal": 4184, "Wh": 3600, "kWh": 3600000,
                 "eV": r("1.602176634") / 10 ** 19, "btu": r("1055.05585262")},
        watt: {"W": 1, "kW": 1000, "MW": 10 ** 6, "hp": 550 * foot * pound * r("9.80665")},
        press: {"Pa": 1, "kPa": 1000, "hPa": 100, "bar": 100000, "atm": 101325, "mmHg": r("133.322387415"),
                "psi": pound * r("9.80665") / (foot / 12) ** 2},
        (0, 0, -1, 0, 0, 0): {"Hz": 1, "kHz": 1000, "MHz": 10 ** 6, "GHz": 10 ** 9, "rpm": r(1, 60)},
        angle: {"rad": 1, "deg": S.Pi / 180, "turn": 2 * S.Pi},
        data: {"bit": 1, "B": 8, "kB": 8000, "MB": 8 * 10 ** 6, "GB": 8 * 10 ** 9, "TB": 8 * 10 ** 12,
               "KiB": 8 * 2 ** 10, "MiB": 8 * 2 ** 20, "GiB": 8 * 2 ** 30, "TiB": 8 * 2 ** 40},
        (0, 0, 0, 1, 0, 0): {"K": 1},
    }
    return {name: (S(size), kind) for kind, names in table.items() for name, size in names.items()}


def unit(tree):
    """The size and the kind of a unit such as km/h or m/s^2."""
    what, *parts = tree
    if what == "$":
        if parts[0] == "min":
            return UNITS["minute"]
        if parts[0] not in UNITS:
            raise Wrong(f"{parts[0]} is not a unit that is known here.")
        return UNITS[parts[0]]
    if what in ("*", "/"):
        (a, kind), (b, other) = unit(parts[0]), unit(parts[1])
        sign = 1 if what == "*" else -1
        return a * b ** sign, tuple(x + sign * y for x, y in zip(kind, other))
    if what == "^" and parts[1][0] == "#" and parts[1][1].isdigit() and int(parts[1][1]) < 10:
        size, kind = unit(parts[0])
        times = int(parts[1][1])
        return size ** times, tuple(one * times for one in kind)
    raise Wrong("Units are written as km, km/h or m/s^2.")


def do_convert(reader, value, start, end):
    value = plain(reader.read(value))
    reader.decimal = True
    warm = {"degc": (S.One, sp.Rational("273.15")), "degf": (sp.Rational(5, 9), sp.Rational("459.67")), "K": (S.One, S.Zero)}
    names = [part[1] if part[0] == "$" else None for part in (start, end)]
    if any(name in ("degc", "degf") for name in names):
        if not all(name in warm for name in names):
            raise Wrong("A temperature is only converted into degc, degf or K.")
        (size, zero), (other, shift) = warm[names[0]], warm[names[1]]
        return sp.nsimplify((value + zero) * size / other - shift)
    (a, kind), (b, other) = unit(start), unit(end)
    if kind != other:
        raise Wrong("These units do not measure the same.")
    return value * a / b


def name_works():
    """Gives the remaining calls the names that the catalog has for them."""
    WORKS.update(operators())
    WORKS.update({
        "neg": work_neg, "!": work_factorial, "°": work_degree, "and": work_and, "or": work_or, "not": work_not, "|": work_with,
        "sum": series(sp.Sum, lambda values: sp.Add(*values)), "product": series(sp.Product, lambda values: sp.Mul(*values)),
        "expand": one_part(sp.expand), "simplify": one_part(sp.simplify), "comdenom": one_part(sp.together),
        "texpand": one_part(sp.expand_trig), "tcollect": one_part(lambda one: sp.fu(one, measure=lambda x: x.count(sp.Mul) * 9 + x.count_ops())),
        "fmin": extreme(-1), "fmax": extreme(1), "arg": one_part(sp.arg),
        "mod": pairwise(rest), "min": among(sp.Min), "max": among(sp.Max),
        "gcd": integers(sp.gcd), "lcm": integers(sp.lcm), "ncr": integers(sp.binomial),
        "npr": integers(lambda n, r: sp.ff(n, r)),
        "hex": based("x", "X"), "bin": based("b", "b"), "oct": based("o", "o"),
        "det": lambda reader, value: square(reader.read(value)).det(), "inv": lambda reader, value: inverse(matrix(reader.read(value))),
        "transpose": lambda reader, value: matrix(reader.read(value)).T, "rank": lambda reader, value: S(matrix(reader.read(value)).rank()),
        "trace": lambda reader, value: square(reader.read(value)).trace(),
        "mean": about(mean), "median": about(median), "variance": about(variance, 2),
        "stdev": about(lambda values: sp.sqrt(variance(values)), 2),
        "tcdf": between(student), "chi2cdf": between(squares),
        "binompdf": binomial(False), "binomcdf": binomial(True), "poissonpdf": poisson(False), "poissoncdf": poisson(True)})
    for name in ("sin", "cos", "tan", "sec", "csc", "cot"):
        WORKS[name] = angle_function(getattr(sp, name))
    for name in ("asin", "acos", "atan"):
        WORKS[name] = inverse_angle(getattr(sp, name))


# From SymPy to trees


def number(text):
    return ["neg", ["#", text[1:]]] if text.startswith("-") else ["#", text]


def added_up(parts):
    """A sum as a tree, with minus signs where they belong."""
    tree = None
    for part in parts:
        minus = part[0] == "neg"
        if tree is None:
            tree = part
        else:
            tree = ["-" if minus else "+", tree, part[1] if minus else part]
    return tree


def multiplied(parts):
    tree = None
    for part in parts:
        tree = part if tree is None else ["*", tree, part]
    return tree or ["#", "1"]


def written(value):
    """A SymPy expression as a tree for the shell."""
    if isinstance(value, Shown):
        return value.tree
    if isinstance(value, str):
        return ["\"", value]
    if isinstance(value, (tuple, sp.Tuple)):
        return ["[]", *map(written, value)]
    if isinstance(value, sp.MatrixBase):
        return ["[]", *(["[]", *map(written, value.row(row))] for row in range(value.rows))]
    if value is S.true or value is True:
        return ["\"", "true"]
    if value is S.false or value is False:
        return ["\"", "false"]
    if value.is_Integer:
        if abs(value) > 10 ** MOST_DIGITS:
            return written(sp.Float(value, DIGITS))
        return number(str(value))
    if value.is_Rational:
        tree = ["/", ["#", str(abs(value.p))], ["#", str(value.q)]]
        return ["neg", tree] if value < 0 else tree
    if value.is_Float:
        return number(decimal(value))
    if value in (S.Pi, S.Exp1, S.ImaginaryUnit, S.Infinity):
        return ["$", {S.Pi: "π", S.Exp1: "e", S.ImaginaryUnit: "i", S.Infinity: "∞"}[value]]
    if value is S.NegativeInfinity:
        return ["neg", ["$", "∞"]]
    if value in (S.NaN, S.ComplexInfinity):
        return ["\"", "undefined"]
    if value.is_Symbol:
        return ["$", value.name]
    if value.is_Add:
        return added_up(map(written, value.as_ordered_terms()))
    if value.is_Mul:
        return product(value)
    if value.is_Pow:
        return raised(value.base, value.exp)
    if isinstance(value, sp.exp):
        return ["^", ["$", "e"], written(value.args[0])]
    if isinstance(value, sp.factorial):
        return ["!", written(value.args[0])]
    if isinstance(value, sp.log) and len(value.args) == 1:
        return ["ln", written(value.args[0])]
    if isinstance(value, sp.core.relational.Relational):
        if value.rhs.free_symbols and not value.lhs.free_symbols:
            value = value.reversed
        signs = {"==": "=", "!=": "!="}
        return [signs.get(value.rel_op, value.rel_op), written(value.lhs), written(value.rhs)]
    if isinstance(value, (sp.And, sp.Or)):
        word = "and" if isinstance(value, sp.And) else "or"
        parts = sorted(value.args, key=place_of)
        tree = None
        for part in map(written, parts):
            tree = part if tree is None else [word, tree, part]
        return tree
    if isinstance(value, sp.Not):
        return ["not", written(value.args[0])]
    if isinstance(value, sp.Piecewise):
        tree = ["\"", "undefined"]
        for inner, condition in reversed(value.args):
            tree = written(inner) if condition is S.true or condition is True else ["when", written(condition), written(inner), tree]
        return tree
    if isinstance(value, (sp.Integral, sp.Sum, sp.Product, sp.Limit)):
        # One without a formula has a type of its own.
        name = next(name for kind, name in (
            (sp.Integral, "integrate"), (sp.Sum, "sum"), (sp.Product, "product"), (sp.Limit, "limit")) if isinstance(value, kind))
        if name == "limit":
            return ["limit", *map(written, value.args[:3])]
        tree = written(value.function)
        for limits in value.limits:
            tree = [name, tree, *map(written, limits)]
        return tree
    if isinstance(value, sp.Derivative):
        tree = written(value.expr)
        for name, times in value.variable_count:
            tree = ["diff", tree, written(name), *([written(times)] if times != 1 else [])]
        return tree
    if isinstance(value, sp.RootSum) or value.has(sp.RootSum) and not value.args:
        raise Wrong("There is a result, but it cannot be written here.")
    if isinstance(value, sp.Function) or value.is_Function:
        name = type(value).__name__ if not isinstance(value, sp.core.function.AppliedUndef) else value.func.__name__
        return [BACK.get(name, name.lower()), *map(written, value.args)]
    if isinstance(value, sp.CRootOf):
        return written(value.evalf(DIGITS))
    raise Wrong("There is a result, but it cannot be written here.")


def place_of(part):
    """Solutions stand in the order of their values, and the names of one in that of the alphabet."""
    while isinstance(part, sp.And):
        part = min(part.args, key=place_of)
    if not isinstance(part, sp.core.relational.Relational):
        return ("", 2, 0, 0)
    if part.rhs.free_symbols and not part.lhs.free_symbols:
        part = part.reversed
    return (str(part.lhs), *order(part.rhs))


def decimal(value):
    """A decimal number without what is beyond its digits."""
    text = sp.Float(value, DIGITS)
    text = sp.printing.sstr(text, full_prec=False)
    digits, _, exponent = text.partition("e")
    if "." in digits:
        digits = digits.rstrip("0").rstrip(".")
    size = int(exponent or 0)
    return digits + (f"E{size}" if size else "")


def raised(base, exponent):
    if exponent.is_Rational and exponent < 0:
        return ["/", ["#", "1"], raised(base, -exponent)]
    if exponent == S.Half:
        return ["sqrt", written(base)]
    if exponent == 1:
        return written(base)
    if exponent.is_Rational and exponent.p == 1 and exponent.q > 2:
        return ["root", written(base), ["#", str(exponent.q)]]
    return ["^", written(base), written(exponent)]


def product(value):
    """A product as a fraction, with its number in front."""
    factor, _ = value.as_coeff_Mul()
    minus = factor.is_number and factor.is_real and factor < 0
    if minus:
        value = -value
        if not value.is_Mul:
            return ["neg", written(value)]
    above, below = [], []
    for part in value.as_ordered_factors():
        if part.is_Rational:
            above += [["#", str(part.p)]] if part.p != 1 else []
            below += [["#", str(part.q)]] if part.q != 1 else []
        elif part.is_Pow and part.exp.is_Rational and part.exp < 0:
            below.append(raised(part.base, -part.exp))
        else:
            above.append(written(part))
    tree = multiplied(above)
    if below:
        tree = ["/", tree, multiplied(below)]
    return ["neg", tree] if minus else tree


# One calculation


def tidied(value):
    """Shortens a result that nobody asked for in a special form."""
    if isinstance(value, Shown) or isinstance(value, str) or not isinstance(value, sp.Basic):
        return value
    if isinstance(value, (sp.Eq, sp.And, sp.Or, sp.Piecewise)) or value.is_Atom:
        return value
    try:
        if value.is_number:
            if value.has(S.ImaginaryUnit):
                value = value.expand(complex=True)
            shorter = sp.radsimp(sp.sqrtdenest(value))
        elif value.has(sp.Integral, sp.Sum, sp.Product):
            return value
        else:
            shorter = sp.simplify(value)
    except (ValueError, TypeError, AttributeError, NotImplementedError):
        return value
    return shorter if shorter.count_ops() < value.count_ops() else value


def approximate(value):
    if isinstance(value, Shown) or isinstance(value, str):
        return value
    if isinstance(value, tuple):
        return tuple(approximate(one) for one in value)
    if isinstance(value, sp.MatrixBase):
        return value.applyfunc(approximate)
    if isinstance(value, (sp.And, sp.Or)):
        return value.func(*(approximate(one) for one in value.args), evaluate=False)
    if isinstance(value, sp.core.relational.Relational):
        return value.func(value.lhs, approximate(value.rhs), evaluate=False)
    if not isinstance(value, sp.Basic) or isinstance(value, sp.logic.boolalg.BooleanAtom):
        return value
    # Small exponents stay whole: x^2 and not x^2.0.
    found = value.evalf(DIGITS + 3, chop=True)
    return found if found.is_number else rounded_numbers(value)


def rounded_numbers(value):
    """Works out the numbers in an expression, but not its exponents."""
    if value.is_Integer or value.is_Symbol:
        return value
    if value.is_number:
        return value.evalf(DIGITS)
    if value.is_Pow and value.exp.is_Rational:
        return rounded_numbers(value.base) ** value.exp
    return value.func(*(rounded_numbers(part) if isinstance(part, sp.Expr) else part for part in value.args))


FORMS = {"factor", "cfactor", "expand", "collect", "comdenom", "partfrac", "texpand", "tcollect", "taylor", "simplify",
         "polyquo", "polyrem", "solve", "csolve", "zeros", "desolve", "tangent", "charpoly", "exact"}


def calculate(request):
    reader = Reader(request)
    tree = request["input"]
    value = reader.read(tree)
    if isinstance(value, (int, float)):
        value = S(value)
    if value in (S.ComplexInfinity, S.NaN):
        raise Wrong("There is no value.")
    if tree[0] not in FORMS:
        value = reader.each(tidied, value) if not isinstance(value, Shown) else value
    answer = {"exact": written(value)}
    try:
        near = written(approximate(value))
    except (TypeError, ValueError, ArithmeticError):
        near = answer["exact"]
    if near != answer["exact"]:
        answer["near"] = near
    # 0.1+0.2 was asked for in decimals and is answered in them.
    answer["decimal"] = reader.decimal or near[0] in ("#", "neg") and near == answer["exact"]
    return answer


def told(error):
    if isinstance(error, Wrong):
        return str(error)
    if isinstance(error, (MemoryError, OverflowError)):
        return "The result is too large."
    if isinstance(error, RecursionError):
        return "This is nested too deeply."
    if isinstance(error, NotImplementedError):
        return "No way to work this out was found."
    if isinstance(error, TypeError) and "positional argument" in str(error):
        return "There are too many or too few parts in the brackets."
    return "This cannot be worked out."


def child(request, output):
    """Calculates in a process of its own, and never returns."""
    try:
        used = int(open("/proc/self/statm").read().split()[0]) * resource.getpagesize()
        resource.setrlimit(resource.RLIMIT_AS, (used + MEMORY, used + MEMORY))
        sys.setrecursionlimit(4000)
        random.seed()
        try:
            answer = {"event": "done", **calculate(request)}
        except BaseException as error:
            if not isinstance(error, Wrong):
                print(f"abacus: {type(error).__name__}: {error}"[:300], file=sys.stderr, flush=True)
            answer = {"event": "failed", "message": told(error)}
        with os.fdopen(output, "w") as file:
            file.write(json.dumps({**answer, "id": request["id"]}))
    finally:
        os._exit(0)


class Service:
    def __init__(self):
        self.selector = selectors.DefaultSelector()
        self.waiting, self.running = [], None

    def emit(self, event):
        print(json.dumps(event), flush=True)

    def begin(self):
        if self.running or not self.waiting:
            return
        request = self.waiting.pop(0)
        source, output = os.pipe()
        process = os.fork()
        if process == 0:
            os.close(source)
            os.dup2(os.open(os.devnull, os.O_RDONLY), 0)
            child(request, output)
        os.close(output)
        os.set_blocking(source, False)
        self.running = {"id": request["id"], "process": process, "source": source, "text": b"", "end": time.monotonic() + SECONDS}
        self.selector.register(source, selectors.EVENT_READ, "answer")

    def end(self):
        running, self.running = self.running, None
        self.selector.unregister(running["source"])
        os.close(running["source"])
        try:
            os.kill(running["process"], signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(running["process"], 0)
        return running

    def stop(self, message):
        running = self.end()
        self.emit({"event": "failed", "id": running["id"], "message": message})

    def answered(self):
        try:
            part = os.read(self.running["source"], 1 << 16)
        except BlockingIOError:
            return
        if part:
            self.running["text"] += part
            return
        running = self.end()
        try:
            self.emit(json.loads(running["text"]))
        except ValueError:
            self.emit({"event": "failed", "id": running["id"], "message": "This needs more memory than there is."})

    def handle(self, request):
        if request["do"] == "work":
            self.waiting.append(request)
        elif request["do"] == "stop":
            self.waiting.clear()
            if self.running:
                self.stop("Stopped.")
        else:
            raise ValueError(f"unknown request {request['do']}")

    def run(self):
        os.set_blocking(0, False)
        self.selector.register(0, selectors.EVENT_READ, "request")
        rest_of_line = b""
        while True:
            self.begin()
            wait = max(0, self.running["end"] - time.monotonic()) if self.running else None
            for key, _ in self.selector.select(wait):
                if key.data == "answer":
                    if self.running and key.fd == self.running["source"]:
                        self.answered()
                    continue
                part = os.read(0, 1 << 16)
                if not part:
                    if self.running:
                        self.end()
                    return
                *lines, rest_of_line = (rest_of_line + part).split(b"\n")
                for line in filter(None, lines):
                    try:
                        self.handle(json.loads(line))
                    except (ValueError, KeyError, TypeError) as error:
                        print(f"abacus: {error}", file=sys.stderr, flush=True)
            if self.running and time.monotonic() >= self.running["end"]:
                self.stop("This takes too long.")


def main():
    try:
        build_names()
        name_works()
    except ImportError as error:
        print(json.dumps({"event": "missing", "message": f"Algebra needs python3-sympy: {error}"}), flush=True)
        # Without an end it would be started again and again.
        sys.stdin.read()
        return
    if "--names" in sys.argv:
        print(json.dumps(sorted({*WORKS, *PLAIN, *TWO_PARTS})))
        return
    print(json.dumps({"event": "ready"}), flush=True)
    Service().run()


if __name__ == "__main__":
    main()
