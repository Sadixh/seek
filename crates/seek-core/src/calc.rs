//! Offline calculator and unit converter.
//!
//! A hand-written recursive-descent parser: there is no code evaluation of
//! any kind. Input length, nesting depth and token count are bounded.
//!
//! Supported: `+ - * / ^ **`, `×`, `÷`, `−`, parentheses, implicit
//! multiplication (`2pi`, `3(4+5)`), postfix `%` (with calculator semantics:
//! `200 + 10%` = 220, `15% of 80` = 12), `!` factorial, functions
//! (`sqrt cbrt abs sin cos tan asin acos atan ln log log2 exp round floor ceil
//! min max pow`), constants (`pi`, `π`, `e`, `tau`), hexadecimal `0x..`,
//! binary `0b..`, scientific `1e3`, and a decimal comma outside function
//! arguments (`3,5 + 1`).
//!
//! Unit conversion: `<expression> <unit> to|in|as|= <unit>`, e.g. `10 km to mi`,
//! `98.6 F in C`, `5 GB to MiB`.

const MAX_INPUT: usize = 256;
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Percent,
    Bang,
    LParen,
    RParen,
    Comma,
}

fn lex(s: &str) -> Option<Vec<Tok>> {
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    // Stack of open parentheses: true = function-call argument list.
    let mut parens: Vec<bool> = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() || c == '_' && i > 0 && b[i - 1].is_ascii_digit() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            // Hex / binary.
            if c == '0' && i + 1 < b.len() && matches!(b[i + 1], 'x' | 'X' | 'b' | 'B') {
                let radix = if matches!(b[i + 1], 'x' | 'X') { 16 } else { 2 };
                let mut j = i + 2;
                let mut digits = String::new();
                while j < b.len() && (b[j].is_digit(radix) || b[j] == '_') {
                    if b[j] != '_' {
                        digits.push(b[j]);
                    }
                    j += 1;
                }
                if !digits.is_empty() {
                    out.push(Tok::Num(u64::from_str_radix(&digits, radix).ok()? as f64));
                    i = j;
                    continue;
                }
            }
            let in_func = parens.last().copied().unwrap_or(false);
            let mut num = String::new();
            let mut seen_dot = false;
            while i < b.len() {
                let ch = b[i];
                if ch.is_ascii_digit() {
                    num.push(ch);
                } else if ch == '_' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
                } else if (ch == '.' || (ch == ',' && !in_func)) && !seen_dot && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
                    num.push('.');
                    seen_dot = true;
                } else {
                    break;
                }
                i += 1;
            }
            // Exponent.
            if i < b.len() && (b[i] == 'e' || b[i] == 'E') {
                let mut j = i + 1;
                let mut exp = String::from("e");
                if j < b.len() && (b[j] == '+' || b[j] == '-') {
                    exp.push(b[j]);
                    j += 1;
                }
                let start = j;
                while j < b.len() && b[j].is_ascii_digit() {
                    exp.push(b[j]);
                    j += 1;
                }
                // Only an exponent if digits follow and no letter continues
                // (so "2e" stays 2·e and "3em" is rejected later).
                if j > start && !(j < b.len() && b[j].is_alphabetic()) {
                    num.push_str(&exp);
                    i = j;
                }
            }
            out.push(Tok::Num(num.parse().ok()?));
            continue;
        }
        if c.is_alphabetic() || c == 'π' || c == '°' || c == 'µ' {
            let mut id = String::new();
            while i < b.len() && (b[i].is_alphanumeric() || matches!(b[i], 'π' | '°' | 'µ' | '²' | '³')) {
                id.push(b[i]);
                i += 1;
            }
            out.push(Tok::Ident(id));
            continue;
        }
        let t = match c {
            '+' => Tok::Plus,
            '-' | '−' | '–' => Tok::Minus,
            '*' | '×' | '·' => {
                if i + 1 < b.len() && b[i + 1] == '*' {
                    i += 1;
                    Tok::Caret
                } else {
                    Tok::Star
                }
            }
            '/' | '÷' => Tok::Slash,
            '^' => Tok::Caret,
            '%' => Tok::Percent,
            '!' => Tok::Bang,
            '(' => {
                parens.push(matches!(out.last(), Some(Tok::Ident(_))));
                Tok::LParen
            }
            ')' => {
                parens.pop();
                Tok::RParen
            }
            ',' | ';' => Tok::Comma,
            _ => return None,
        };
        out.push(t);
        i += 1;
    }
    Some(out)
}

#[derive(Clone, Copy, Debug)]
struct Val {
    v: f64,
    percent: bool,
}

impl Val {
    fn n(v: f64) -> Self {
        Val { v, percent: false }
    }
    fn get(self) -> f64 {
        if self.percent { self.v / 100.0 } else { self.v }
    }
}

struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
    depth: usize,
    /// True once any operator or function was used.
    op: bool,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn next(&mut self) -> Option<&Tok> {
        let t = self.t.get(self.i);
        self.i += 1;
        t
    }

    fn expr(&mut self) -> Option<Val> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let mut lhs = self.product()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Plus) => 1.0,
                Some(Tok::Minus) => -1.0,
                _ => break,
            };
            self.i += 1;
            self.op = true;
            let rhs = self.product()?;
            let base = lhs.get();
            let r = if rhs.percent { base * rhs.v / 100.0 } else { rhs.v };
            lhs = Val::n(base + op * r);
        }
        self.depth -= 1;
        Some(lhs)
    }

    fn product(&mut self) -> Option<Val> {
        let mut lhs = self.unary()?;
        loop {
            match self.peek() {
                Some(Tok::Star) => {
                    self.i += 1;
                    self.op = true;
                    let r = self.unary()?;
                    lhs = Val::n(lhs.get() * r.get());
                }
                Some(Tok::Slash) => {
                    self.i += 1;
                    self.op = true;
                    let r = self.unary()?.get();
                    if r == 0.0 {
                        return None;
                    }
                    lhs = Val::n(lhs.get() / r);
                }
                Some(Tok::Ident(id)) if id.eq_ignore_ascii_case("of") && lhs.percent => {
                    self.i += 1;
                    self.op = true;
                    let r = self.unary()?;
                    lhs = Val::n(lhs.get() * r.get());
                }
                Some(Tok::Ident(id)) if id.eq_ignore_ascii_case("mod") => {
                    self.i += 1;
                    self.op = true;
                    let r = self.unary()?.get();
                    if r == 0.0 {
                        return None;
                    }
                    lhs = Val::n(lhs.get().rem_euclid(r));
                }
                // Implicit multiplication: 2pi, 3(4), (1+2)(3+4).
                Some(Tok::LParen) => {
                    self.op = true;
                    let r = self.unary()?;
                    lhs = Val::n(lhs.get() * r.get());
                }
                Some(Tok::Ident(id)) if (is_const(id) && !id.eq_ignore_ascii_case("e")) || is_func(id) => {
                    self.op = true;
                    let r = self.unary()?;
                    lhs = Val::n(lhs.get() * r.get());
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn unary(&mut self) -> Option<Val> {
        match self.peek() {
            Some(Tok::Minus) => {
                self.i += 1;
                let v = self.unary()?;
                Some(Val { v: -v.v, percent: v.percent })
            }
            Some(Tok::Plus) => {
                self.i += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Option<Val> {
        let base = self.postfix()?;
        if let Some(Tok::Caret) = self.peek() {
            self.i += 1;
            self.op = true;
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return None;
            }
            let e = self.unary()?;
            self.depth -= 1;
            return Some(Val::n(base.get().powf(e.get())));
        }
        Some(base)
    }

    fn postfix(&mut self) -> Option<Val> {
        let mut v = self.primary()?;
        loop {
            match self.peek() {
                Some(Tok::Percent) => {
                    self.i += 1;
                    self.op = true;
                    if v.percent {
                        return None;
                    }
                    v.percent = true;
                }
                Some(Tok::Bang) => {
                    self.i += 1;
                    self.op = true;
                    let n = v.get();
                    if n < 0.0 || n.fract() != 0.0 || n > 170.0 {
                        return None;
                    }
                    v = Val::n((1..=n as u64).fold(1.0, |a, k| a * k as f64));
                }
                _ => break,
            }
        }
        Some(v)
    }

    fn primary(&mut self) -> Option<Val> {
        match self.next()?.clone() {
            Tok::Num(n) => Some(Val::n(n)),
            Tok::LParen => {
                let v = self.expr()?;
                match self.next() {
                    Some(Tok::RParen) => Some(v),
                    _ => None,
                }
            }
            Tok::Ident(id) => {
                let lid = id.to_lowercase();
                if let Some(c) = constant(&lid) {
                    return Some(Val::n(c));
                }
                if !is_func(&lid) {
                    return None;
                }
                self.op = true;
                if self.next() != Some(&Tok::LParen) {
                    return None;
                }
                let mut args = Vec::new();
                if self.peek() != Some(&Tok::RParen) {
                    loop {
                        args.push(self.expr()?.get());
                        match self.next() {
                            Some(Tok::Comma) => continue,
                            Some(Tok::RParen) => break,
                            _ => return None,
                        }
                    }
                } else {
                    self.i += 1;
                }
                apply(&lid, &args).map(Val::n)
            }
            _ => None,
        }
    }
}

fn constant(id: &str) -> Option<f64> {
    match id {
        "pi" | "π" => Some(std::f64::consts::PI),
        "e" => Some(std::f64::consts::E),
        "tau" => Some(std::f64::consts::TAU),
        _ => None,
    }
}

fn is_const(id: &str) -> bool {
    constant(&id.to_lowercase()).is_some()
}

const FUNCS: &[&str] =
    &["sqrt", "cbrt", "abs", "sin", "cos", "tan", "asin", "acos", "atan", "ln", "log", "log2", "exp", "round", "floor", "ceil", "min", "max", "pow"];

fn is_func(id: &str) -> bool {
    FUNCS.contains(&id.to_lowercase().as_str())
}

fn apply(f: &str, a: &[f64]) -> Option<f64> {
    let one = || if a.len() == 1 { Some(a[0]) } else { None };
    Some(match f {
        "sqrt" => {
            let x = one()?;
            if x < 0.0 {
                return None;
            }
            x.sqrt()
        }
        "cbrt" => one()?.cbrt(),
        "abs" => one()?.abs(),
        "sin" => one()?.sin(),
        "cos" => one()?.cos(),
        "tan" => one()?.tan(),
        "asin" => one()?.asin(),
        "acos" => one()?.acos(),
        "atan" => one()?.atan(),
        "ln" => one()?.ln(),
        "log" => one()?.log10(),
        "log2" => one()?.log2(),
        "exp" => one()?.exp(),
        "round" => one()?.round(),
        "floor" => one()?.floor(),
        "ceil" => one()?.ceil(),
        "min" if !a.is_empty() => a.iter().copied().fold(f64::INFINITY, f64::min),
        "max" if !a.is_empty() => a.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        "pow" if a.len() == 2 => a[0].powf(a[1]),
        _ => return None,
    })
}

/// Evaluates an arithmetic expression. Returns `None` if the input is not a
/// complete, valid expression, or if it is a bare number (nothing to compute).
pub fn evaluate(input: &str) -> Option<f64> {
    eval_inner(input, true)
}

fn eval_inner(input: &str, require_op: bool) -> Option<f64> {
    let s = input.trim();
    if s.is_empty() || s.len() > MAX_INPUT {
        return None;
    }
    let toks = lex(s)?;
    if toks.is_empty() || toks.len() > 200 {
        return None;
    }
    let mut p = Parser { t: &toks, i: 0, depth: 0, op: false };
    let v = p.expr()?;
    if p.i != toks.len() || (require_op && !p.op) {
        return None;
    }
    let r = v.get();
    r.is_finite().then_some(r)
}

/// Heuristic: inputs made only of digits and dashes (dates, phone numbers,
/// version-like strings) are not offered as calculations unless forced.
pub fn looks_like_identifier(s: &str) -> bool {
    let t = s.trim();
    t.contains('-') && t.chars().all(|c| c.is_ascii_digit() || c == '-')
}

// ───────────────────────────── units ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dim {
    Length,
    Mass,
    Volume,
    Area,
    Speed,
    Time,
    Data,
    Temp,
    Energy,
    Pressure,
    Angle,
}

struct Unit {
    names: &'static [&'static str],
    /// Case-sensitive names (checked before the case-insensitive list).
    exact: &'static [&'static str],
    dim: Dim,
    factor: f64,
    symbol: &'static str,
}

macro_rules! u {
    ($dim:ident, $f:expr, $sym:expr, [$($n:expr),*]) => {
        Unit { names: &[$($n),*], exact: &[], dim: Dim::$dim, factor: $f, symbol: $sym }
    };
    ($dim:ident, $f:expr, $sym:expr, [$($n:expr),*], exact [$($e:expr),*]) => {
        Unit { names: &[$($n),*], exact: &[$($e),*], dim: Dim::$dim, factor: $f, symbol: $sym }
    };
}

static UNITS: &[Unit] = &[
    // Length (metre)
    u!(Length, 1e-9, "nm", ["nm", "nanometer", "nanometers", "nanometre", "nanometres"]),
    u!(Length, 1e-6, "µm", ["µm", "um", "micrometer", "micrometers", "micron", "microns"]),
    u!(Length, 1e-3, "mm", ["mm", "millimeter", "millimeters", "millimetre", "millimetres"]),
    u!(Length, 1e-2, "cm", ["cm", "centimeter", "centimeters", "centimetre", "centimetres"]),
    u!(Length, 1.0, "m", ["m", "meter", "meters", "metre", "metres"]),
    u!(Length, 1e3, "km", ["km", "kilometer", "kilometers", "kilometre", "kilometres"]),
    u!(Length, 0.0254, "in", ["in", "inch", "inches", "\""]),
    u!(Length, 0.3048, "ft", ["ft", "foot", "feet", "'"]),
    u!(Length, 0.9144, "yd", ["yd", "yard", "yards"]),
    u!(Length, 1609.344, "mi", ["mi", "mile", "miles"]),
    u!(Length, 1852.0, "nmi", ["nmi", "nauticalmile", "nauticalmiles"]),
    // Mass (kilogram)
    u!(Mass, 1e-6, "mg", ["mg", "milligram", "milligrams"]),
    u!(Mass, 1e-3, "g", ["g", "gram", "grams", "gr"]),
    u!(Mass, 1.0, "kg", ["kg", "kilogram", "kilograms", "kilo", "kilos"]),
    u!(Mass, 1e3, "t", ["t", "tonne", "tonnes", "ton", "tons"]),
    u!(Mass, 0.45359237, "lb", ["lb", "lbs", "pound", "pounds"]),
    u!(Mass, 0.028349523125, "oz", ["oz", "ounce", "ounces"]),
    u!(Mass, 6.35029318, "st", ["st", "stone", "stones"]),
    // Volume (litre)
    u!(Volume, 1e-3, "mL", ["ml", "milliliter", "milliliters", "millilitre", "millilitres"]),
    u!(Volume, 1e-2, "cL", ["cl", "centiliter", "centiliters"]),
    u!(Volume, 1e-1, "dL", ["dl", "deciliter", "deciliters"]),
    u!(Volume, 1.0, "L", ["l", "liter", "liters", "litre", "litres"]),
    u!(Volume, 1e3, "m³", ["m3", "m³", "cubicmeter", "cubicmeters"]),
    u!(Volume, 3.785411784, "gal", ["gal", "gallon", "gallons"]),
    u!(Volume, 0.946352946, "qt", ["qt", "quart", "quarts"]),
    u!(Volume, 0.473176473, "pt", ["pt", "pint", "pints"]),
    u!(Volume, 0.2365882365, "cup", ["cup", "cups"]),
    u!(Volume, 0.0295735295625, "fl oz", ["floz", "fluidounce", "fluidounces"]),
    u!(Volume, 0.01478676478125, "tbsp", ["tbsp", "tablespoon", "tablespoons"]),
    u!(Volume, 0.00492892159375, "tsp", ["tsp", "teaspoon", "teaspoons"]),
    // Area (square metre)
    u!(Area, 1e-6, "mm²", ["mm2", "mm²"]),
    u!(Area, 1e-4, "cm²", ["cm2", "cm²"]),
    u!(Area, 1.0, "m²", ["m2", "m²", "sqm"]),
    u!(Area, 1e6, "km²", ["km2", "km²"]),
    u!(Area, 1e4, "ha", ["ha", "hectare", "hectares"]),
    u!(Area, 4046.8564224, "ac", ["ac", "acre", "acres"]),
    u!(Area, 0.09290304, "ft²", ["ft2", "ft²", "sqft"]),
    u!(Area, 0.00064516, "in²", ["in2", "in²", "sqin"]),
    u!(Area, 2_589_988.110336, "mi²", ["mi2", "mi²", "sqmi"]),
    // Speed (m/s)
    u!(Speed, 1.0, "m/s", ["m/s", "mps"]),
    u!(Speed, 1.0 / 3.6, "km/h", ["km/h", "kmh", "kph"]),
    u!(Speed, 0.44704, "mph", ["mph"]),
    u!(Speed, 1852.0 / 3600.0, "kn", ["kn", "knot", "knots"]),
    u!(Speed, 0.3048, "ft/s", ["ft/s", "fps"]),
    // Time (second)
    u!(Time, 1e-3, "ms", ["ms", "millisecond", "milliseconds"]),
    u!(Time, 1.0, "s", ["s", "sec", "secs", "second", "seconds"]),
    u!(Time, 60.0, "min", ["min", "mins", "minute", "minutes"]),
    u!(Time, 3600.0, "h", ["h", "hr", "hrs", "hour", "hours"]),
    u!(Time, 86400.0, "d", ["d", "day", "days"]),
    u!(Time, 604800.0, "wk", ["wk", "week", "weeks"]),
    u!(Time, 31_557_600.0, "yr", ["yr", "yrs", "year", "years"]),
    // Data (byte). Decimal SI prefixes for KB/MB/GB/TB; binary for KiB…TiB.
    u!(Data, 0.125, "bit", ["bit", "bits"]),
    u!(Data, 125.0, "kbit", ["kbit", "kilobit", "kilobits"], exact ["kb", "Kb"]),
    u!(Data, 125_000.0, "Mbit", ["mbit", "megabit", "megabits"], exact["Mb"]),
    u!(Data, 125_000_000.0, "Gbit", ["gbit", "gigabit", "gigabits"], exact["Gb"]),
    u!(Data, 1.0, "B", ["b", "byte", "bytes"], exact["B"]),
    u!(Data, 1e3, "KB", ["kb", "kilobyte", "kilobytes"], exact ["KB", "kB"]),
    u!(Data, 1e6, "MB", ["mb", "megabyte", "megabytes"], exact["MB"]),
    u!(Data, 1e9, "GB", ["gb", "gigabyte", "gigabytes"], exact["GB"]),
    u!(Data, 1e12, "TB", ["tb", "terabyte", "terabytes"], exact["TB"]),
    u!(Data, 1e15, "PB", ["pb", "petabyte", "petabytes"]),
    u!(Data, 1024.0, "KiB", ["kib", "kibibyte", "kibibytes"]),
    u!(Data, 1_048_576.0, "MiB", ["mib", "mebibyte", "mebibytes"]),
    u!(Data, 1_073_741_824.0, "GiB", ["gib", "gibibyte", "gibibytes"]),
    u!(Data, 1_099_511_627_776.0, "TiB", ["tib", "tebibyte", "tebibytes"]),
    // Temperature (handled specially; factor unused)
    u!(Temp, 0.0, "°C", ["c", "°c", "celsius", "degc"]),
    u!(Temp, 1.0, "°F", ["f", "°f", "fahrenheit", "degf"]),
    u!(Temp, 2.0, "K", ["k", "kelvin", "kelvins"]),
    // Energy (joule)
    u!(Energy, 1.0, "J", ["j", "joule", "joules"]),
    u!(Energy, 1e3, "kJ", ["kj", "kilojoule", "kilojoules"]),
    u!(Energy, 4.184, "cal", ["cal", "calorie", "calories"]),
    u!(Energy, 4184.0, "kcal", ["kcal", "kilocalorie", "kilocalories"]),
    u!(Energy, 3600.0, "Wh", ["wh"]),
    u!(Energy, 3.6e6, "kWh", ["kwh"]),
    // Pressure (pascal)
    u!(Pressure, 1.0, "Pa", ["pa", "pascal", "pascals"]),
    u!(Pressure, 1e3, "kPa", ["kpa"]),
    u!(Pressure, 1e5, "bar", ["bar", "bars"]),
    u!(Pressure, 6894.757293168, "psi", ["psi"]),
    u!(Pressure, 101_325.0, "atm", ["atm"]),
    // Angle (radian)
    u!(Angle, std::f64::consts::PI / 180.0, "°", ["deg", "degree", "degrees", "°"]),
    u!(Angle, 1.0, "rad", ["rad", "radian", "radians"]),
];

fn find_unit(name: &str) -> Option<&'static Unit> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    if let Some(u) = UNITS.iter().find(|u| u.exact.contains(&n)) {
        return Some(u);
    }
    let l = n.to_lowercase().replace(' ', "");
    UNITS.iter().find(|u| u.names.contains(&l.as_str()))
}

fn to_kelvin(v: f64, u: &Unit) -> f64 {
    match u.factor as i32 {
        0 => v + 273.15,
        1 => (v - 32.0) * 5.0 / 9.0 + 273.15,
        _ => v,
    }
}

fn from_kelvin(k: f64, u: &Unit) -> f64 {
    match u.factor as i32 {
        0 => k - 273.15,
        1 => (k - 273.15) * 9.0 / 5.0 + 32.0,
        _ => k,
    }
}

/// A completed conversion.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversion {
    pub value: f64,
    pub from_symbol: &'static str,
    pub input: f64,
    pub to_symbol: &'static str,
}

/// Splits "<lhs> <unit>" at the trailing unit token.
fn split_value_unit(s: &str) -> Option<(f64, &'static Unit)> {
    let s = s.trim();
    // Try the longest unit suffix first (e.g. "fl oz", "km/h").
    let mut cut_points: Vec<usize> = s
        .char_indices()
        .filter(|(i, c)| {
            *i > 0 && !c.is_whitespace() && {
                let prev = s[..*i].chars().next_back().unwrap_or(' ');
                prev.is_whitespace() || prev.is_ascii_digit() || prev == ')' || prev == '.'
            }
        })
        .map(|(i, _)| i)
        .collect();
    cut_points.sort_unstable();
    for &i in &cut_points {
        let (lhs, unit) = s.split_at(i);
        if let Some(u) = find_unit(unit)
            && let Some(v) = eval_inner(lhs, false)
        {
            return Some((v, u));
        }
    }
    None
}

/// Converts `"<expr> <unit> to|in|as|= <unit>"`.
pub fn convert(input: &str) -> Option<Conversion> {
    let s = input.trim();
    if s.len() > MAX_INPUT {
        return None;
    }
    let lower = s.to_lowercase();
    for sep in [" to ", " in ", " as ", " = ", " -> ", " => "] {
        if let Some(pos) = lower.rfind(sep) {
            let (lhs, rhs) = (&s[..pos], &s[pos + sep.len()..]);
            let to = find_unit(rhs)?;
            let (v, from) = split_value_unit(lhs)?;
            if from.dim != to.dim {
                return None;
            }
            let value = if from.dim == Dim::Temp { from_kelvin(to_kelvin(v, from), to) } else { v * from.factor / to.factor };
            return value.is_finite().then_some(Conversion { value, from_symbol: from.symbol, input: v, to_symbol: to.symbol });
        }
    }
    None
}

/// Formats a number for display: up to 12 significant digits, no trailing
/// zeros, thousands grouped with thin spaces when `group` is set.
pub fn format_number(v: f64, group: bool) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-9..1e15).contains(&a) {
        let s = format!("{v:.10e}");
        // Trim mantissa zeros: 1.2340000000e5 -> 1.234e5
        if let Some((m, e)) = s.split_once('e') {
            let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
            return format!("{m}e{e}");
        }
        return s;
    }
    let int_digits = a.log10().floor() as i32 + 1;
    let decimals = (12 - int_digits).clamp(0, 15) as usize;
    let mut s = format!("{v:.decimals$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if s == "-0" {
        s = "0".into();
    }
    if !group {
        return s;
    }
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') { ("-", r) } else { ("", s.as_str()) };
    let (int, frac) = rest.split_once('.').map_or((rest, None), |(i, f)| (i, Some(f)));
    let mut g = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            g.push('\u{202F}');
        }
        g.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{g}.{f}"),
        None => format!("{sign}{g}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> f64 {
        evaluate(s).unwrap_or_else(|| panic!("failed: {s}"))
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9 * b.abs().max(1.0)
    }

    #[test]
    fn arithmetic() {
        assert_eq!(ev("1+2*3"), 7.0);
        assert_eq!(ev("(1+2)*3"), 9.0);
        assert_eq!(ev("2^3^2"), 512.0);
        assert_eq!(ev("-2^2"), -4.0);
        assert_eq!(ev("2**10"), 1024.0);
        assert_eq!(ev("10/4"), 2.5);
        assert_eq!(ev("7 mod 3"), 1.0);
        assert_eq!(ev("5!"), 120.0);
        assert_eq!(ev("2(3+4)"), 14.0);
        assert!(close(ev("2pi"), std::f64::consts::TAU));
        assert_eq!(ev("0x1F + 0b11"), 34.0);
        assert_eq!(ev("1e3 * 2"), 2000.0);
        assert_eq!(ev("3 × 4 ÷ 2 − 1"), 5.0);
        assert_eq!(ev("1_000 + 1"), 1001.0);
    }

    #[test]
    fn percentages() {
        assert_eq!(ev("200 + 10%"), 220.0);
        assert_eq!(ev("200 - 25%"), 150.0);
        assert_eq!(ev("15% of 80"), 12.0);
        assert_eq!(ev("50 * 10%"), 5.0);
    }

    #[test]
    fn functions() {
        assert_eq!(ev("sqrt(16)"), 4.0);
        assert_eq!(ev("max(1,5,3)"), 5.0);
        assert_eq!(ev("min(1.5, 2)"), 1.5);
        assert_eq!(ev("pow(2,8)"), 256.0);
        assert!(close(ev("log(1000)"), 3.0));
        assert_eq!(ev("round(2.6)"), 3.0);
    }

    #[test]
    fn decimal_comma() {
        assert_eq!(ev("3,5 + 1"), 4.5);
        assert_eq!(ev("max(1,2)"), 2.0);
    }

    #[test]
    fn rejects() {
        for s in ["", "42", "abc", "1+", "(1", "1/0", "sqrt(-1)", "2e", "hello world", "1 2", "system(rm)", "%", "1%%", "171!", "(-1)!", "1.5!"] {
            assert!(evaluate(s).is_none(), "{s} should be rejected");
        }
        let deep = "(".repeat(100) + "1" + &")".repeat(100);
        assert!(evaluate(&deep).is_none());
        assert!(evaluate(&"1+".repeat(500)).is_none());
    }

    #[test]
    fn identifiers() {
        assert!(looks_like_identifier("2024-05-17"));
        assert!(looks_like_identifier("555-1234"));
        assert!(!looks_like_identifier("5 - 3"));
    }

    #[test]
    fn conversions() {
        let c = convert("10 km to mi").unwrap();
        assert!(close(c.value, 6.213711922373339));
        assert!(close(convert("100 f in c").unwrap().value, 37.77777777777778));
        assert!(close(convert("0 C to K").unwrap().value, 273.15));
        assert!(close(convert("5 GB to MB").unwrap().value, 5000.0));
        assert!(close(convert("1 GiB to MiB").unwrap().value, 1024.0));
        assert!(close(convert("100 Mb to MB").unwrap().value, 12.5));
        assert!(close(convert("1.5 kg in lb").unwrap().value, 3.306933932773163));
        assert!(close(convert("60 mph to km/h").unwrap().value, 96.56064));
        assert!(close(convert("2*3 m to cm").unwrap().value, 600.0));
        assert!(close(convert("90 deg to rad").unwrap().value, std::f64::consts::FRAC_PI_2));
        assert!(convert("10 km to kg").is_none());
        assert!(convert("ten km to mi").is_none());
        assert!(convert("report in docs").is_none());
    }

    #[test]
    fn formatting() {
        assert_eq!(format_number(0.1 + 0.2, false), "0.3");
        assert_eq!(format_number(1234567.5, true), "1\u{202F}234\u{202F}567.5");
        assert_eq!(format_number(-1234.0, true), "-1\u{202F}234");
        assert_eq!(format_number(2.0, false), "2");
        assert_eq!(format_number(1e20, false), "1e20");
        assert_eq!(format_number(1.0 / 3.0, false), "0.333333333333");
    }
}
