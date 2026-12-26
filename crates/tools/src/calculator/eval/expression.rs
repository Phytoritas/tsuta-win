//! Precedence shared by scientific and fixed-width arithmetic.
pub(super) enum Pending<'a> {
    Group(&'a str),
    Prefix(&'a str),
    Binary(&'a str, u8),
}

impl Pending<'_> {
    fn rank(&self) -> u8 {
        match self {
            Self::Group(_) => 0,
            Self::Prefix(_) => 7,
            Self::Binary(_, priority) => *priority,
        }
    }
}

pub(super) trait Math {
    type Number;
    const REAL: bool;
    fn number(&self, text: &mut &str) -> Option<Self::Number>;
    fn unary(&self, op: &str, x: Self::Number) -> Option<Self::Number>;
    fn binary(&self, op: &str, x: Self::Number, y: Self::Number) -> Option<Self::Number>;

    fn apply(&self, op: Pending<'_>, values: &mut Vec<Self::Number>) -> Option<()> {
        let right = values.pop()?;
        let result = match op {
            Pending::Group(name) | Pending::Prefix(name) => self.unary(name, right)?,
            Pending::Binary(name, _) => self.binary(name, values.pop()?, right)?,
        };
        values.push(result);
        Some(())
    }

    fn parse(&self, mut text: &str) -> Option<Self::Number> {
        let mut values = Vec::new();
        let mut ops = Vec::<Pending<'_>>::new();
        let mut operand = true;
        while !text.trim_start().is_empty() {
            text = text.trim_start();
            let symbol = text.get(..1)?;
            if operand {
                if matches!(symbol, "-" | "+" | "~") {
                    ops.push(Pending::Prefix(symbol));
                    text = &text[1..];
                } else {
                    let tail = if Self::REAL { text.trim_start_matches(|c: char| c.is_ascii_alphabetic()) } else { text };
                    if let Some(after) = tail.trim_start().strip_prefix('(') {
                        let name = &text[..text.len() - tail.len()];
                        ops.push(Pending::Group(name));
                        text = after;
                    } else {
                        values.push(self.number(&mut text)?);
                        operand = false;
                    }
                }
            } else if symbol == ")" {
                loop {
                    let action = ops.pop()?;
                    let group = matches!(action, Pending::Group(_));
                    self.apply(action, &mut values)?;
                    if group {
                        break;
                    }
                }
                text = &text[1..];
            } else if Self::REAL && matches!(symbol, "!" | "%") {
                self.apply(Pending::Prefix(symbol), &mut values)?;
                text = &text[1..];
            } else {
                let op = match text.get(..2) {
                    Some(shift @ ("<<" | ">>")) => shift,
                    _ => symbol,
                };
                let power = op == "^" && Self::REAL;
                let priority = match op {
                    "|" => 1,
                    "^" if power => 8,
                    "^" => 2,
                    "&" => 3,
                    "<<" | ">>" => 4,
                    "+" | "-" => 5,
                    "*" | "/" | "%" => 6,
                    _ => return None,
                };
                // Powers associate to the right, unlike the other operators.
                while ops.last().is_some_and(|top| top.rank() >= priority + u8::from(power)) {
                    self.apply(ops.pop()?, &mut values)?;
                }
                ops.push(Pending::Binary(op, priority));
                text = &text[op.len()..];
                operand = true;
            }
        }
        if operand {
            return None;
        }
        while let Some(op) = ops.pop() {
            if matches!(op, Pending::Group(_)) {
                return None;
            }
            self.apply(op, &mut values)?;
        }
        let value = values.pop()?;
        values.is_empty().then_some(value)
    }
}
