//! Engineering functions: number-base conversion (two's complement, ten
//! digits), bitwise operations, unit conversion and complex numbers.

use crate::formula::eval::{to_text, Val};
use crate::formula::functions::{done, each_value, lift, num, Args, S, R};
use crate::formula::value::{format_general, ErrorKind, Value};

pub(super) const NAMES: &[&str] = &[
    "BIN2DEC", "BIN2HEX", "BIN2OCT", "DEC2BIN", "DEC2HEX", "DEC2OCT", "HEX2BIN", "HEX2DEC", "HEX2OCT", "OCT2BIN",
    "OCT2DEC", "OCT2HEX", "BITAND", "BITOR", "BITXOR", "BITLSHIFT", "BITRSHIFT", "DELTA", "GESTEP", "CONVERT",
    "COMPLEX", "IMREAL", "IMAGINARY", "IMABS", "IMARGUMENT", "IMCONJUGATE", "IMSUM", "IMSUB", "IMPRODUCT", "IMDIV",
    "IMPOWER", "IMSQRT", "IMEXP", "IMLN", "IMLOG10", "IMLOG2", "IMSIN", "IMCOS", "IMTAN",
];

pub(super) fn call(name: &str, a: &Args) -> Option<Val> {
    let base = |from: u32, to: u32| lift(a, 1, 2, move |s| convert_base(s, from, to));
    Some(match name {
        "BIN2DEC" => base(2, 10),
        "BIN2HEX" => base(2, 16),
        "BIN2OCT" => base(2, 8),
        "DEC2BIN" => base(10, 2),
        "DEC2HEX" => base(10, 16),
        "DEC2OCT" => base(10, 8),
        "HEX2BIN" => base(16, 2),
        "HEX2DEC" => base(16, 10),
        "HEX2OCT" => base(16, 8),
        "OCT2BIN" => base(8, 2),
        "OCT2DEC" => base(8, 10),
        "OCT2HEX" => base(8, 16),
        "BITAND" => bits(a, |x, y| Ok(x & y)),
        "BITOR" => bits(a, |x, y| Ok(x | y)),
        "BITXOR" => bits(a, |x, y| Ok(x ^ y)),
        "BITLSHIFT" => lift(a, 2, 2, |s| shift(s, true)),
        "BITRSHIFT" => lift(a, 2, 2, |s| shift(s, false)),
        "DELTA" => lift(a, 1, 2, |s| num(if s.num(0)? == s.num_or(1, 0.0)? { 1.0 } else { 0.0 })),
        "GESTEP" => lift(a, 1, 2, |s| num(if s.num(0)? >= s.num_or(1, 0.0)? { 1.0 } else { 0.0 })),
        "CONVERT" => lift(a, 3, 3, |s| num(convert(s.num(0)?, &s.text(1)?, &s.text(2)?)?)),
        "COMPLEX" => lift(a, 2, 3, |s| {
            let suffix = s.text_or(2, "i")?;
            if suffix != "i" && suffix != "j" && !suffix.is_empty() {
                return Err(ErrorKind::Value);
            }
            let suffix = if suffix.is_empty() { 'i' } else { suffix.chars().next().unwrap_or('i') };
            Ok(Value::Text(C { re: s.num(0)?, im: s.num(1)? }.format(suffix)))
        }),
        "IMREAL" => im1(a, |z, _| num(z.re)),
        "IMAGINARY" => im1(a, |z, _| num(z.im)),
        "IMABS" => im1(a, |z, _| num(z.abs())),
        "IMARGUMENT" => im1(a, |z, _| if z.re == 0.0 && z.im == 0.0 { Err(ErrorKind::Div0) } else { num(z.arg()) }),
        "IMCONJUGATE" => im1(a, |z, sf| text(C { re: z.re, im: -z.im }, sf)),
        "IMSQRT" => im1(a, |z, sf| text(z.ln().scale(0.5).exp_or_zero(z), sf)),
        "IMEXP" => im1(a, |z, sf| text(z.exp(), sf)),
        "IMLN" => im1(a, |z, sf| if z.abs() == 0.0 { Err(ErrorKind::Num) } else { text(z.ln(), sf) }),
        "IMLOG10" => im1(a, |z, sf| if z.abs() == 0.0 { Err(ErrorKind::Num) } else { text(z.ln().scale(1.0 / std::f64::consts::LN_10), sf) }),
        "IMLOG2" => im1(a, |z, sf| if z.abs() == 0.0 { Err(ErrorKind::Num) } else { text(z.ln().scale(1.0 / std::f64::consts::LN_2), sf) }),
        "IMSIN" => im1(a, |z, sf| text(C { re: z.re.sin() * z.im.cosh(), im: z.re.cos() * z.im.sinh() }, sf)),
        "IMCOS" => im1(a, |z, sf| text(C { re: z.re.cos() * z.im.cosh(), im: -z.re.sin() * z.im.sinh() }, sf)),
        "IMTAN" => im1(a, |z, sf| {
            let s = C { re: z.re.sin() * z.im.cosh(), im: z.re.cos() * z.im.sinh() };
            let c = C { re: z.re.cos() * z.im.cosh(), im: -z.re.sin() * z.im.sinh() };
            text(s.div(c)?, sf)
        }),
        "IMPOWER" => lift(a, 2, 2, |s| {
            let (z, sf) = complex_arg(s.get(0))?;
            let p = s.num(1)?;
            if z.abs() == 0.0 {
                return if p > 0.0 { text(C { re: 0.0, im: 0.0 }, sf) } else { Err(ErrorKind::Num) };
            }
            let (r, t) = (z.abs().powf(p), z.arg() * p);
            text(C { re: r * t.cos(), im: r * t.sin() }, sf)
        }),
        "IMDIV" => lift(a, 2, 2, |s| {
            let (x, sf) = complex_arg(s.get(0))?;
            let (y, sf2) = complex_arg(s.get(1))?;
            text(x.div(y)?, merge_suffix(sf, sf2)?)
        }),
        "IMSUB" => lift(a, 2, 2, |s| {
            let (x, sf) = complex_arg(s.get(0))?;
            let (y, sf2) = complex_arg(s.get(1))?;
            text(C { re: x.re - y.re, im: x.im - y.im }, merge_suffix(sf, sf2)?)
        }),
        "IMSUM" => done(fold_complex(a, C { re: 0.0, im: 0.0 }, |x, y| C { re: x.re + y.re, im: x.im + y.im })),
        "IMPRODUCT" => done(fold_complex(a, C { re: 1.0, im: 0.0 }, |x, y| C { re: x.re * y.re - x.im * y.im, im: x.re * y.im + x.im * y.re })),
        _ => return None,
    })
}

// ------------------------------------------------------------- bases

/// Bits available in each base's ten digits.
fn width(radix: u32) -> u32 {
    match radix {
        2 => 10,
        8 => 30,
        _ => 40,
    }
}

fn convert_base(s: &S, from: u32, to: u32) -> R<Value> {
    // Parse the input to a signed integer.
    let n: i64 = if from == 10 {
        let x = s.num(0)?.trunc();
        let bits = width(to);
        let lim = (1i64 << (bits - 1)) as f64;
        if x < -lim || x >= lim {
            return Err(ErrorKind::Num);
        }
        x as i64
    } else {
        let t = match s.get(0) {
            Value::Number(n) => format_general(*n),
            other => to_text(other)?,
        };
        let t = t.trim();
        if t.len() > 10 {
            return Err(ErrorKind::Num);
        }
        let v = if t.is_empty() { 0 } else { i64::from_str_radix(t, from).map_err(|_| ErrorKind::Num)? };
        let bits = width(from);
        // Ten digits with the top bit set: a negative number.
        if t.len() == 10 && v >= 1i64 << (bits - 1) { v - (1i64 << bits) } else { v }
    };
    if to == 10 {
        return num(n as f64);
    }
    let bits = width(to);
    if n < -(1i64 << (bits - 1)) || n >= 1i64 << (bits - 1) {
        return Err(ErrorKind::Num);
    }
    if n < 0 {
        let v = (n + (1i64 << bits)) as u64;
        return Ok(Value::Text(radix_text(v, to)));
    }
    let digits = radix_text(n as u64, to);
    if s.has(1) {
        let places = s.num(1)?.trunc();
        if places < 0.0 || places > 10.0 || (places as usize) < digits.len() {
            return Err(ErrorKind::Num);
        }
        return Ok(Value::Text(format!("{:0>w$}", digits, w = places as usize)));
    }
    Ok(Value::Text(digits))
}

fn radix_text(v: u64, radix: u32) -> String {
    match radix {
        2 => format!("{:b}", v),
        8 => format!("{:o}", v),
        _ => format!("{:X}", v),
    }
}

const MAX_BITS_VALUE: f64 = 281_474_976_710_655.0; // 2^48 - 1

fn bit_arg(x: f64) -> R<u64> {
    if x < 0.0 || x > MAX_BITS_VALUE || x.fract() != 0.0 {
        return Err(ErrorKind::Num);
    }
    Ok(x as u64)
}

fn bits(a: &Args, f: fn(u64, u64) -> R<u64>) -> Val {
    lift(a, 2, 2, move |s| num(f(bit_arg(s.num(0)?)?, bit_arg(s.num(1)?)?)? as f64))
}

fn shift(s: &S, left: bool) -> R<Value> {
    let x = bit_arg(s.num(0)?)?;
    let k = s.num(1)?.trunc();
    if k.abs() > 53.0 {
        return Err(ErrorKind::Num);
    }
    let k = if left { k } else { -k } as i32;
    let r = if k >= 0 { (x as u128) << k } else { (x >> (-k)) as u128 };
    if r as f64 > MAX_BITS_VALUE {
        return Err(ErrorKind::Num);
    }
    num(r as f64)
}

// ------------------------------------------------------------- units

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Mass,
    Length,
    Time,
    Pressure,
    Force,
    Energy,
    Power,
    Magnetism,
    Temperature,
    Volume,
    Area,
    Information,
    Speed,
}

/// (name, kind, value in the kind's base unit, takes metric prefixes)
const UNITS: &[(&str, Kind, f64, bool)] = &[
    ("g", Kind::Mass, 1.0, true),
    ("sg", Kind::Mass, 14_593.902_937_206_4, false),
    ("lbm", Kind::Mass, 453.592_37, false),
    ("u", Kind::Mass, 1.660_539_040e-24, true),
    ("ozm", Kind::Mass, 28.349_523_125, false),
    ("grain", Kind::Mass, 0.064_798_91, false),
    ("cwt", Kind::Mass, 45_359.237, false),
    ("shweight", Kind::Mass, 45_359.237, false),
    ("uk_cwt", Kind::Mass, 50_802.345_44, false),
    ("lcwt", Kind::Mass, 50_802.345_44, false),
    ("stone", Kind::Mass, 6_350.293_18, false),
    ("ton", Kind::Mass, 907_184.74, false),
    ("uk_ton", Kind::Mass, 1_016_046.908_8, false),
    ("LTON", Kind::Mass, 1_016_046.908_8, false),
    ("m", Kind::Length, 1.0, true),
    ("mi", Kind::Length, 1_609.344, false),
    ("Nmi", Kind::Length, 1_852.0, false),
    ("in", Kind::Length, 0.0254, false),
    ("ft", Kind::Length, 0.3048, false),
    ("yd", Kind::Length, 0.9144, false),
    ("ang", Kind::Length, 1e-10, true),
    ("ell", Kind::Length, 1.143, false),
    ("ly", Kind::Length, 9_460_730_472_580_800.0, true),
    ("parsec", Kind::Length, 30_856_775_812_815_500.0, true),
    ("pc", Kind::Length, 30_856_775_812_815_500.0, true),
    ("Pica", Kind::Length, 0.000_352_777_777_777_778, false),
    ("Picapt", Kind::Length, 0.000_352_777_777_777_778, false),
    ("pica", Kind::Length, 0.004_233_333_333_333_33, false),
    ("survey_mi", Kind::Length, 1_609.347_218_694_44, false),
    ("yr", Kind::Time, 31_557_600.0, false),
    ("day", Kind::Time, 86_400.0, false),
    ("d", Kind::Time, 86_400.0, false),
    ("hr", Kind::Time, 3_600.0, false),
    ("mn", Kind::Time, 60.0, false),
    ("min", Kind::Time, 60.0, false),
    ("sec", Kind::Time, 1.0, true),
    ("s", Kind::Time, 1.0, true),
    ("Pa", Kind::Pressure, 1.0, true),
    ("p", Kind::Pressure, 1.0, true),
    ("atm", Kind::Pressure, 101_325.0, true),
    ("at", Kind::Pressure, 101_325.0, true),
    ("mmHg", Kind::Pressure, 133.322_368_421, true),
    ("psi", Kind::Pressure, 6_894.757_293_168_36, false),
    ("Torr", Kind::Pressure, 133.322_368_421_053, false),
    ("N", Kind::Force, 1.0, true),
    ("dyn", Kind::Force, 1e-5, true),
    ("dy", Kind::Force, 1e-5, true),
    ("lbf", Kind::Force, 4.448_221_615_260_5, false),
    ("pond", Kind::Force, 0.009_806_65, true),
    ("J", Kind::Energy, 1.0, true),
    ("e", Kind::Energy, 1e-7, true),
    ("c", Kind::Energy, 4.184, true),
    ("cal", Kind::Energy, 4.1868, true),
    ("eV", Kind::Energy, 1.602_176_620_8e-19, true),
    ("ev", Kind::Energy, 1.602_176_620_8e-19, true),
    ("HPh", Kind::Energy, 2_684_519.537_696_17, false),
    ("hh", Kind::Energy, 2_684_519.537_696_17, false),
    ("Wh", Kind::Energy, 3_600.0, true),
    ("wh", Kind::Energy, 3_600.0, true),
    ("flb", Kind::Energy, 1.355_817_948_331_4, false),
    ("BTU", Kind::Energy, 1_055.055_852_62, false),
    ("btu", Kind::Energy, 1_055.055_852_62, false),
    ("HP", Kind::Power, 745.699_871_582_27, false),
    ("h", Kind::Power, 745.699_871_582_27, false),
    ("PS", Kind::Power, 735.498_75, false),
    ("W", Kind::Power, 1.0, true),
    ("w", Kind::Power, 1.0, true),
    ("T", Kind::Magnetism, 1.0, true),
    ("ga", Kind::Magnetism, 1e-4, true),
    ("C", Kind::Temperature, 0.0, false),
    ("cel", Kind::Temperature, 0.0, false),
    ("F", Kind::Temperature, 0.0, false),
    ("fah", Kind::Temperature, 0.0, false),
    ("K", Kind::Temperature, 0.0, true),
    ("kel", Kind::Temperature, 0.0, true),
    ("Rank", Kind::Temperature, 0.0, false),
    ("Reau", Kind::Temperature, 0.0, false),
    ("l", Kind::Volume, 0.001, true),
    ("L", Kind::Volume, 0.001, true),
    ("lt", Kind::Volume, 0.001, true),
    ("tsp", Kind::Volume, 4.928_921_593_75e-6, false),
    ("tspm", Kind::Volume, 5e-6, false),
    ("tbs", Kind::Volume, 1.478_676_478_125e-5, false),
    ("oz", Kind::Volume, 2.957_352_956_25e-5, false),
    ("cup", Kind::Volume, 0.000_236_588_236_5, false),
    ("pt", Kind::Volume, 0.000_473_176_473, false),
    ("us_pt", Kind::Volume, 0.000_473_176_473, false),
    ("uk_pt", Kind::Volume, 0.000_568_261_25, false),
    ("qt", Kind::Volume, 0.000_946_352_946, false),
    ("uk_qt", Kind::Volume, 0.001_136_522_5, false),
    ("gal", Kind::Volume, 0.003_785_411_784, false),
    ("uk_gal", Kind::Volume, 0.004_546_09, false),
    ("m3", Kind::Volume, 1.0, true),
    ("m^3", Kind::Volume, 1.0, true),
    ("mi3", Kind::Volume, 4_168_181_825.440_58, false),
    ("ft3", Kind::Volume, 0.028_316_846_592, false),
    ("in3", Kind::Volume, 1.638_706_4e-5, false),
    ("yd3", Kind::Volume, 0.764_554_857_984, false),
    ("barrel", Kind::Volume, 0.158_987_294_928, false),
    ("bushel", Kind::Volume, 0.035_239_070_166_88, false),
    ("MTON", Kind::Volume, 1.132_673_863_68, false),
    ("m2", Kind::Area, 1.0, true),
    ("m^2", Kind::Area, 1.0, true),
    ("mi2", Kind::Area, 2_589_988.110_336, false),
    ("ft2", Kind::Area, 0.092_903_04, false),
    ("in2", Kind::Area, 0.000_645_16, false),
    ("yd2", Kind::Area, 0.836_127_36, false),
    ("ha", Kind::Area, 10_000.0, false),
    ("uk_acre", Kind::Area, 4_046.856_422_4, false),
    ("us_acre", Kind::Area, 4_046.872_609_874_25, false),
    ("ar", Kind::Area, 100.0, true),
    ("Nmi2", Kind::Area, 3_429_904.0, false),
    ("ang2", Kind::Area, 1e-20, true),
    ("bit", Kind::Information, 1.0, true),
    ("byte", Kind::Information, 8.0, true),
    ("m/s", Kind::Speed, 1.0, true),
    ("m/sec", Kind::Speed, 1.0, true),
    ("m/h", Kind::Speed, 1.0 / 3600.0, true),
    ("m/hr", Kind::Speed, 1.0 / 3600.0, true),
    ("mph", Kind::Speed, 0.447_04, false),
    ("kn", Kind::Speed, 0.514_444_444_444_444, false),
    ("admkn", Kind::Speed, 0.514_773_333_333_333, false),
];

const PREFIXES: &[(&str, f64)] = &[
    ("Y", 1e24),
    ("Z", 1e21),
    ("E", 1e18),
    ("P", 1e15),
    ("T", 1e12),
    ("G", 1e9),
    ("M", 1e6),
    ("k", 1e3),
    ("h", 1e2),
    ("da", 1e1),
    ("e", 1e1),
    ("d", 1e-1),
    ("c", 1e-2),
    ("m", 1e-3),
    ("u", 1e-6),
    ("n", 1e-9),
    ("p", 1e-12),
    ("f", 1e-15),
    ("a", 1e-18),
    ("z", 1e-21),
    ("y", 1e-24),
];

const BINARY_PREFIXES: &[(&str, f64)] = &[
    ("Yi", 1_208_925_819_614_629_174_706_176.0),
    ("Zi", 1_180_591_620_717_411_303_424.0),
    ("Ei", 1_152_921_504_606_846_976.0),
    ("Pi", 1_125_899_906_842_624.0),
    ("Ti", 1_099_511_627_776.0),
    ("Gi", 1_073_741_824.0),
    ("Mi", 1_048_576.0),
    ("ki", 1_024.0),
];

/// (kind, factor to the base unit, the unit's own name, prefix factor).
fn unit(name: &str) -> Option<(Kind, f64, &'static str, f64)> {
    if let Some(&(n, k, f, _)) = UNITS.iter().find(|u| u.0 == name) {
        return Some((k, f, n, 1.0));
    }
    let squared = |k: Kind| matches!(k, Kind::Area);
    let cubed = |k: Kind| matches!(k, Kind::Volume);
    for &(p, pf) in BINARY_PREFIXES.iter().chain(PREFIXES) {
        if let Some(rest) = name.strip_prefix(p)
            && let Some(&(n, k, f, prefixable)) = UNITS.iter().find(|u| u.0 == rest)
        {
            let binary = BINARY_PREFIXES.iter().any(|b| b.0 == p);
            if !prefixable || (binary && k != Kind::Information) {
                continue;
            }
            // Prefixes scale lengths inside areas and volumes (km2 = 1e6 m2).
            let pf = if squared(k) && rest.ends_with('2') {
                pf * pf
            } else if cubed(k) && rest.ends_with('3') {
                pf * pf * pf
            } else {
                pf
            };
            return Some((k, f, n, pf));
        }
    }
    None
}

fn to_kelvin(x: f64, unit: &str) -> f64 {
    match unit {
        "C" | "cel" => x + 273.15,
        "F" | "fah" => (x - 32.0) * 5.0 / 9.0 + 273.15,
        "Rank" => x * 5.0 / 9.0,
        "Reau" => x * 1.25 + 273.15,
        _ => x,
    }
}

fn from_kelvin(k: f64, unit: &str) -> f64 {
    match unit {
        "C" | "cel" => k - 273.15,
        "F" | "fah" => (k - 273.15) * 9.0 / 5.0 + 32.0,
        "Rank" => k * 9.0 / 5.0,
        "Reau" => (k - 273.15) * 0.8,
        _ => k,
    }
}

fn convert(x: f64, from: &str, to: &str) -> R<f64> {
    let (k1, f1, n1, p1) = unit(from).ok_or(ErrorKind::NA)?;
    let (k2, f2, n2, p2) = unit(to).ok_or(ErrorKind::NA)?;
    if k1 != k2 {
        return Err(ErrorKind::NA);
    }
    if k1 == Kind::Temperature {
        return Ok(from_kelvin(to_kelvin(x * p1, n1), n2) / p2);
    }
    Ok(x * p1 * f1 / (f2 * p2))
}

// ------------------------------------------------------------- complex

#[derive(Clone, Copy, Debug)]
struct C {
    re: f64,
    im: f64,
}

impl C {
    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }

    fn exp(self) -> C {
        let r = self.re.exp();
        C { re: r * self.im.cos(), im: r * self.im.sin() }
    }

    fn ln(self) -> C {
        C { re: self.abs().ln(), im: self.arg() }
    }

    fn scale(self, k: f64) -> C {
        C { re: self.re * k, im: self.im * k }
    }

    /// exp of self, or zero when `z` is zero (√0).
    fn exp_or_zero(self, z: C) -> C {
        if z.abs() == 0.0 { C { re: 0.0, im: 0.0 } } else { self.exp() }
    }

    fn div(self, y: C) -> R<C> {
        let d = y.re * y.re + y.im * y.im;
        if d == 0.0 {
            return Err(ErrorKind::Num);
        }
        Ok(C { re: (self.re * y.re + self.im * y.im) / d, im: (self.im * y.re - self.re * y.im) / d })
    }

    fn format(self, suffix: char) -> String {
        let clean = |x: f64| {
            let r = crate::formula::value::round_significant(x, 15);
            if r.abs() < 1e-15 { 0.0 } else { r }
        };
        let (re, im) = (clean(self.re), clean(self.im));
        let im_text = |im: f64| match im {
            1.0 => String::new(),
            -1.0 => "-".to_string(),
            x => format_general(x),
        };
        match (re == 0.0, im == 0.0) {
            (_, true) => format_general(re),
            (true, false) => format!("{}{}", im_text(im), suffix),
            (false, false) => {
                let sign = if im > 0.0 { "+" } else { "" };
                format!("{}{}{}{}", format_general(re), sign, im_text(im), suffix)
            }
        }
    }
}

fn parse_complex(t: &str) -> Option<(C, Option<char>)> {
    let t = t.trim();
    if t.is_empty() {
        return Some((C { re: 0.0, im: 0.0 }, None));
    }
    if let Ok(x) = t.parse::<f64>() {
        return Some((C { re: x, im: 0.0 }, None));
    }
    let suffix = t.chars().last()?;
    if suffix != 'i' && suffix != 'j' {
        return None;
    }
    let body = &t[..t.len() - 1];
    // Split at the last + or - that is not the first char or part of an exponent.
    let bytes = body.as_bytes();
    let mut split = None;
    for i in (1..bytes.len()).rev() {
        if (bytes[i] == b'+' || bytes[i] == b'-') && !matches!(bytes[i - 1], b'e' | b'E') {
            split = Some(i);
            break;
        }
    }
    let coef = |s: &str| -> Option<f64> {
        match s {
            "" | "+" => Some(1.0),
            "-" => Some(-1.0),
            s => s.parse().ok(),
        }
    };
    let (re, im) = match split {
        Some(i) => (body[..i].parse().ok()?, coef(&body[i..])?),
        None => (0.0, coef(body)?),
    };
    Some((C { re, im }, Some(suffix)))
}

fn complex_arg(v: &Value) -> R<(C, Option<char>)> {
    match v {
        Value::Number(n) => Ok((C { re: *n, im: 0.0 }, None)),
        Value::Bool(_) => Err(ErrorKind::Value),
        Value::Error(e) => Err(*e),
        other => parse_complex(&to_text(other)?).ok_or(ErrorKind::Num),
    }
}

fn merge_suffix(a: Option<char>, b: Option<char>) -> R<Option<char>> {
    match (a, b) {
        (Some(x), Some(y)) if x != y => Err(ErrorKind::Value),
        (x, y) => Ok(x.or(y)),
    }
}

fn text(z: C, suffix: Option<char>) -> R<Value> {
    if !z.re.is_finite() || !z.im.is_finite() {
        return Err(ErrorKind::Num);
    }
    Ok(Value::Text(z.format(suffix.unwrap_or('i'))))
}

fn im1(a: &Args, f: fn(C, Option<char>) -> R<Value>) -> Val {
    lift(a, 1, 1, move |s| {
        let (z, sf) = complex_arg(s.get(0))?;
        f(z, sf)
    })
}

fn fold_complex(a: &Args, start: C, f: fn(C, C) -> C) -> R<Value> {
    a.arity(1, 255)?;
    let mut acc = start;
    let mut suffix = None;
    each_value(a, 0..a.len(), &mut |v, _| {
        let (z, sf) = complex_arg(v)?;
        suffix = merge_suffix(suffix, sf)?;
        acc = f(acc, z);
        Ok(())
    })?;
    text(acc, suffix)
}

#[cfg(test)]
mod tests {
    use crate::formula::functions::testing::*;

    #[test]
    fn bases() {
        let g = Grid::default();
        assert_eq!(g.eval("DEC2BIN(9)"), t("1001"));
        assert_eq!(g.eval("DEC2BIN(9, 8)"), t("00001001"));
        assert_eq!(g.eval("DEC2BIN(-100)"), t("1110011100"));
        assert_eq!(g.eval("DEC2BIN(512)"), err(ErrorKind::Num));
        assert_eq!(g.eval("DEC2BIN(9, 2)"), err(ErrorKind::Num));
        assert_eq!(g.eval("DEC2HEX(-54)"), t("FFFFFFFFCA"));
        assert_eq!(g.eval("DEC2OCT(58, 3)"), t("072"));
        assert_eq!(g.eval("BIN2DEC(1100100)"), n(100.0));
        assert_eq!(g.eval("BIN2DEC(\"1111111111\")"), n(-1.0));
        assert_eq!(g.eval("HEX2DEC(\"FFFFFFFF5B\")"), n(-165.0));
        assert_eq!(g.eval("HEX2BIN(\"FFFFFFFE00\")"), t("1000000000"));
        assert_eq!(g.eval("HEX2BIN(\"1FF\")"), t("111111111"));
        assert_eq!(g.eval("OCT2HEX(\"7777777533\")"), t("FFFFFFFF5B"));
        assert_eq!(g.eval("BIN2HEX(11111011, 4)"), t("00FB"));
        assert_eq!(g.eval("HEX2DEC(\"G\")"), err(ErrorKind::Num));
    }

    #[test]
    fn bitwise() {
        let g = Grid::default();
        assert_eq!(g.eval("BITAND(13, 25)"), n(9.0));
        assert_eq!(g.eval("BITOR(23, 10)"), n(31.0));
        assert_eq!(g.eval("BITXOR(5, 3)"), n(6.0));
        assert_eq!(g.eval("BITLSHIFT(4, 2)"), n(16.0));
        assert_eq!(g.eval("BITRSHIFT(13, 2)"), n(3.0));
        assert_eq!(g.eval("BITLSHIFT(4, -2)"), n(1.0));
        assert_eq!(g.eval("BITAND(-1, 1)"), err(ErrorKind::Num));
        assert_eq!(g.eval("DELTA(5, 5)"), n(1.0));
        assert_eq!(g.eval("GESTEP(-4, -5)"), n(1.0));
    }

    #[test]
    fn units() {
        let g = Grid::default();
        close(g.eval("CONVERT(1, \"lbm\", \"kg\")"), 0.453_592_37);
        close(g.eval("CONVERT(68, \"F\", \"C\")"), 20.0);
        close(g.eval("CONVERT(100, \"C\", \"K\")"), 373.15);
        assert_eq!(g.eval("CONVERT(2.5, \"ft\", \"sec\")"), err(ErrorKind::NA));
        close(g.eval("CONVERT(6, \"tsp\", \"tbs\")"), 2.0);
        close(g.eval("CONVERT(6, \"gal\", \"l\")"), 22.712_470_704);
        close(g.eval("CONVERT(1, \"km\", \"mi\")"), 0.621_371_192_237_334);
        close(g.eval("CONVERT(1, \"km2\", \"m2\")"), 1e6);
        close(g.eval("CONVERT(1, \"kibyte\", \"bit\")"), 8192.0);
        close(g.eval("CONVERT(1, \"hr\", \"mn\")"), 60.0);
        close(g.eval("CONVERT(1, \"mph\", \"m/s\")"), 0.447_04);
        assert_eq!(g.eval("CONVERT(1, \"xyz\", \"m\")"), err(ErrorKind::NA));
    }

    #[test]
    fn complex_numbers() {
        let g = Grid::default();
        assert_eq!(g.eval("COMPLEX(3, 4)"), t("3+4i"));
        assert_eq!(g.eval("COMPLEX(3, -1, \"j\")"), t("3-j"));
        assert_eq!(g.eval("COMPLEX(0, 1)"), t("i"));
        assert_eq!(g.eval("COMPLEX(2, 0)"), t("2"));
        assert_eq!(g.eval("IMABS(\"3+4i\")"), n(5.0));
        assert_eq!(g.eval("IMREAL(\"6-9i\")"), n(6.0));
        assert_eq!(g.eval("IMAGINARY(\"-i\")"), n(-1.0));
        assert_eq!(g.eval("IMCONJUGATE(\"3+4i\")"), t("3-4i"));
        assert_eq!(g.eval("IMSUM(\"3+4i\", \"5-3i\")"), t("8+i"));
        assert_eq!(g.eval("IMSUB(\"13+4i\", \"5+3i\")"), t("8+i"));
        assert_eq!(g.eval("IMPRODUCT(\"3+4i\", \"5-3i\")"), t("27+11i"));
        assert_eq!(g.eval("IMDIV(\"-238+240i\", \"10+24i\")"), t("5+12i"));
        // Excel shows the same rounding noise.
        assert_eq!(g.eval("IMPOWER(\"2+3i\", 3)"), t("-46+9.00000000000001i"));
        assert_eq!(g.eval("IMSQRT(\"-4\")"), t("2i"));
        assert_eq!(g.eval("IMEXP(\"0\")"), t("1"));
        assert_eq!(g.eval("IMLN(\"0\")"), err(ErrorKind::Num));
        assert_eq!(g.eval("IMSUM(\"1+i\", \"1+j\")"), err(ErrorKind::Value));
        assert_eq!(g.eval("IMABS(\"x\")"), err(ErrorKind::Num));
        close(g.eval("IMARGUMENT(\"3+4i\")"), 0.927_295_218_001_612);
        assert_eq!(g.eval("IMSIN(\"0\")"), t("0"));
    }
}
