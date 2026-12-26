//! Use the same exact fractions and unit names as the search box.
//! Scientific functions and fixed-width integer operations have their own grammar.
mod expression;
use chrono::NaiveDate;
use expression::Math;
use tsuta_index::{Commands, Reader, Reading, local_now};

fn read(text: &str) -> Reading {
    Reader { now: local_now(), folder: &|_| None, commands: &Commands::default() }.read(text).reading
}

pub fn standard(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Keep the exact search-box grammar for ordinary input. Deeply nested
    // pastes use the heap-based parser, as do decimal exponents and leading zeroes.
    if text.len() <= 256
        && let Reading::Sum(sum) = read(text)
    {
        return sum.value.map(|v| v.plain());
    }
    if text.parse::<f64>().is_ok_and(f64::is_finite) {
        return Some(text.to_string());
    }
    scientific(text, true)
}

pub fn units(value: &str, from: &str, to: &str) -> Option<String> {
    if !value.trim().parse::<f64>().is_ok_and(f64::is_finite) {
        return None;
    }
    if let Reading::Units(conversion) = read(&format!("{} {from} to {to}", value.trim())) {
        Some(format!("{} {to}", conversion.to.plain()))
    } else {
        None
    }
}

pub fn date(from: &str, to: &str) -> Option<String> {
    let date = |text: &str| NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok();
    let from = date(from)?;
    if let Some(to) = date(to) {
        let days = (to - from).num_days();
        let unit = crate::frame::tr("일", if days.abs() == 1 { " day" } else { " days" });
        return Some(format!("{days}{unit}"));
    }
    let add = chrono::TimeDelta::try_days(to.trim().parse().ok()?)?;
    Some(from.checked_add_signed(add)?.to_string())
}

pub fn scientific(text: &str, degrees: bool) -> Option<String> {
    let normalized = text.replace('×', "*").replace('÷', "/").replace('−', "-").replace('π', "pi");
    let value = Real { degrees }.parse(&normalized)?;
    Some(if value == 0.0 {
        "0".into()
    } else if value.abs() < 1e-10 || value.abs() >= 1e15 {
        format!("{value:e}")
    } else {
        format!("{value:.14}").trim_end_matches('0').trim_end_matches('.').to_string()
    })
}

struct Real {
    degrees: bool,
}

impl Math for Real {
    type Number = f64;
    const REAL: bool = true;

    fn number(&self, text: &mut &str) -> Option<f64> {
        for (word, value) in [("pi", std::f64::consts::PI), ("e", std::f64::consts::E)] {
            if let Some(after) = text.strip_prefix(word) {
                *text = after;
                return Some(value);
            }
        }
        let end = text.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        let mut count = text.len() - end.len();
        if let Some(exponent) = end.strip_prefix(['e', 'E']) {
            let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            let tail = digits.trim_start_matches(|c: char| c.is_ascii_digit());
            if tail.len() == digits.len() {
                return None;
            }
            count = text.len() - tail.len();
        }
        let value = text[..count].parse::<f64>().ok()?;
        *text = &text[count..];
        value.is_finite().then_some(value)
    }

    fn unary(&self, name: &str, x: f64) -> Option<f64> {
        let rad = if self.degrees { x.to_radians() } else { x };
        let angle = |n: f64| if self.degrees { n.to_degrees() } else { n };
        let result = match name {
            "" | "+" => x,
            "-" => -x,
            "sin" => rad.sin(),
            "cos" => rad.cos(),
            "tan" if rad.cos().abs() > f64::EPSILON => rad.tan(),
            "asin" => angle(x.asin()),
            "acos" => angle(x.acos()),
            "atan" => angle(x.atan()),
            "sinh" => x.sinh(),
            "cosh" => x.cosh(),
            "tanh" => x.tanh(),
            "ln" => x.ln(),
            "log" => x.log10(),
            "exp" => x.exp(),
            "sqrt" => x.sqrt(),
            "abs" => x.abs(),
            "cbrt" => x.cbrt(),
            "%" => x / 100.,
            "!" if x >= 0. && x.fract() == 0. => {
                let mut product = 1.;
                for i in 1..=x as u64 {
                    product *= i as f64;
                    if !product.is_finite() {
                        return None;
                    }
                }
                product
            }
            _ => return None,
        };
        result.is_finite().then_some(result)
    }

    fn binary(&self, op: &str, left: f64, right: f64) -> Option<f64> {
        let value = match op {
            "+" => left + right,
            "-" => left - right,
            "*" => left * right,
            "/" => left / right,
            "^" => left.powf(right),
            _ => return None,
        };
        value.is_finite().then_some(value)
    }
}

pub fn programmer(text: &str, base: u32, bits: u32) -> Option<u64> {
    Bits { base, mask: u64::MAX >> (64 - bits) }.parse(text)
}

struct Bits {
    base: u32,
    mask: u64,
}

impl Math for Bits {
    type Number = u64;
    const REAL: bool = false;

    fn number(&self, text: &mut &str) -> Option<u64> {
        let tail = text.trim_start_matches(|c: char| c.is_digit(self.base));
        let value = u64::from_str_radix(&text[..text.len() - tail.len()], self.base).ok()?;
        *text = tail;
        Some(value & self.mask)
    }
    fn unary(&self, op: &str, x: u64) -> Option<u64> {
        let value = match op {
            "" | "+" => x,
            "~" => !x,
            "-" => x.wrapping_neg(),
            _ => return None,
        };
        Some(value & self.mask)
    }
    fn binary(&self, op: &str, x: u64, y: u64) -> Option<u64> {
        let value = match op {
            "|" => x | y,
            "^" => x ^ y,
            "&" => x & y,
            "<<" => x.checked_shl(y.try_into().ok()?).unwrap_or_default(),
            ">>" => x.checked_shr(y.try_into().ok()?).unwrap_or_default(),
            "+" => x.wrapping_add(y),
            "-" => x.wrapping_sub(y),
            "*" => x.wrapping_mul(y),
            "/" => x.checked_div(y)?,
            "%" => x.checked_rem(y)?,
            _ => return None,
        };
        Some(value & self.mask)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expressions_keep_precedence_and_integer_width() {
        assert_eq!(standard("0.1+0.2").as_deref(), Some("0.3"));
        assert_eq!(scientific("sin(30)+sqrt(4)^3", true).as_deref(), Some("8.5"));
        assert_eq!(scientific("1/0", true), None);
        assert_eq!(scientific("-2^3^2", true).as_deref(), Some("-512"));
        assert_eq!(scientific("2^-3", true).as_deref(), Some("0.125"));
        assert_eq!(scientific("4!+1e-2", true).as_deref(), Some("24.01"));
        assert_eq!(scientific("sin(()", true), None);
        assert_eq!(programmer("FF+2", 16, 8), Some(1));
        assert_eq!(programmer("~0 & (3 << 4)", 10, 64), Some(48));
        assert_eq!(date("2024-02-28", "1").as_deref(), Some("2024-02-29"));
        assert_eq!(units("100", "°C", "°F").as_deref(), Some("212 °F"));
        let nested = format!("{}1+2{}", "(".repeat(8192), ")".repeat(8192));
        assert_eq!(standard(&nested).as_deref(), Some("3"));
        assert_eq!(programmer(&nested, 10, 64), Some(3));
    }
}
