mod eval;
use crate::frame::{Align, Context, Event, Rect, Style, Tool, Ui, Weight, tr};
use chrono::{Datelike, Local, Months, NaiveDate};
use std::ffi::OsString;

const ENTRY: u64 = 20;
const SECOND: u64 = 21;
const PAD: u64 = 100;
const QUANTITY: &[&str] = &["7", "8", "9", "⌫", "4", "5", "6", "C", "1", "2", "3", "±", "0", "00", ".", "="];
const BASIC: &[&str] =
    &["%", "CE", "C", "⌫", "1/x", "x²", "√", "÷", "7", "8", "9", "×", "4", "5", "6", "−", "1", "2", "3", "+", "±", "0", ".", "="];
const SCIENCE: &[&str] = &[
    "sin", "cos", "tan", "ln", "log", "⌫", "asin", "acos", "atan", "exp", "abs", "C", "π", "e", "(", ")", "!", "÷", "x²", "√",
    "7", "8", "9", "×", "^", "%", "4", "5", "6", "−", "1/x", "±", "1", "2", "3", "+", "sinh", "cosh", "tanh", "0", ".", "=",
];
const BITS: &[&str] = &[
    "A", "B", "C", "D", "E", "F", "AND", "OR", "XOR", "NOT", "AC", "⌫", "<<", ">>", "7", "8", "9", "÷", "(", ")", "4", "5", "6",
    "×", "%", "±", "1", "2", "3", "−", "ROL", "ROR", "0", "00", "+", "=",
];
const BASES: [u32; 4] = [16, 10, 8, 2];
const GROUPS: &[(&str, &str, &[&str])] = &[
    ("길이", "Length", &["mm", "cm", "m", "km", "µm", "in", "ft", "yd", "mi"]),
    ("넓이", "Area", &["m²", "평", "cm²", "ha", "a", "km²", "ac"]),
    ("질량", "Mass", &["kg", "lb", "mg", "g", "t", "oz", "근", "돈", "µg"]),
    ("부피", "Volume", &["L", "mL", "µL", "m³", "gal", "cup"]),
    ("온도", "Temperature", &["°C", "°F", "K"]),
    ("속도", "Speed", &["km/h", "m/s", "mph"]),
    ("데이터", "Data", &["GB", "MB", "KB", "B", "TB"]),
    ("시간", "Time", &["min", "h", "s", "d", "week"]),
    ("압력", "Pressure", &["kPa", "bar", "Pa", "hPa", "MPa", "atm", "psi"]),
    ("에너지", "Energy", &["kJ", "J", "MJ", "kWh", "kcal"]),
];

#[derive(Default)]
struct Calculator {
    mode: usize,
    expressions: [String; 5],
    second: String,
    answer: String,
    memory: f64,
    history: Vec<(usize, String, String)>,
    group: usize,
    from: usize,
    to: usize,
    base: u32,
    bits: u32,
    radians: bool,
    solved: bool,
    calendar: Option<NaiveDate>,
    end_date: bool,
}

pub fn open(args: &[OsString]) -> crate::Opening {
    let mut app = Calculator { base: 10, bits: 64, to: 1, ..Default::default() };
    app.expressions[0] = args.iter().filter_map(|s| s.to_str()).filter(|s| !s.starts_with('/')).collect::<Vec<_>>().join(" ");
    app.expressions[3] = Local::now().date_naive().to_string();
    app.second = app.expressions[3].clone();
    app.evaluate(false);
    Ok(Some(Box::new(app)))
}

fn display(n: u64, base: u32) -> String {
    match base {
        16 => format!("{n:X}"),
        8 => format!("{n:o}"),
        2 => format!("{n:b}"),
        _ => n.to_string(),
    }
}

impl Calculator {
    fn value(&self) -> Option<String> {
        let text = &self.expressions[self.mode];
        match self.mode {
            0 => eval::standard(text),
            1 => eval::scientific(text, !self.radians),
            2 => eval::programmer(text, self.base, self.bits).map(|n| display(n, self.base)),
            3 => eval::date(text, &self.second),
            _ => {
                let (_, _, units) = GROUPS[self.group];
                if self.from == self.to {
                    return text.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| format!("{n} {}", units[self.to]));
                }
                eval::units(text, units[self.from], units[self.to])
            }
        }
    }

    fn evaluate(&mut self, commit: bool) {
        let value = self.value();
        let text = &mut self.expressions[self.mode];
        self.answer = value.clone().unwrap_or_else(|| {
            if text.is_empty() {
                "0".into()
            } else if commit {
                tr("식을 확인해 주세요", "Check the expression").into()
            } else {
                "…".into()
            }
        });
        if commit && let Some(answer) = value {
            self.history.push((self.mode, text.clone(), answer.clone()));
            if self.mode <= 2 {
                *text = answer;
                self.solved = true;
            }
        }
    }

    fn pad(&self) -> &'static [&'static str] {
        match self.mode {
            1 => SCIENCE,
            2 => BITS,
            4 => QUANTITY,
            _ => BASIC,
        }
    }

    fn press(&mut self, word: &str) {
        if word == "=" {
            self.evaluate(true);
            return;
        }
        let text = &mut self.expressions[self.mode];
        if self.solved && word.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            text.clear();
        }
        self.solved = false;
        match word {
            "C" if self.mode != 2 => text.clear(),
            "AC" => text.clear(),
            "CE" => {
                while text.ends_with(|c: char| c.is_ascii_digit() || c == '.') {
                    text.pop();
                }
            }
            "⌫" => {
                text.pop();
            }
            "±" if self.mode == 4 || text.is_empty() => {
                if text.starts_with('-') {
                    text.remove(0);
                } else {
                    text.insert(0, '-');
                }
            }
            "±" => {
                *text = if let Some(n) = text.strip_prefix("-(").and_then(|s| s.strip_suffix(')')) {
                    n.into()
                } else {
                    format!("-({text})")
                }
            }
            "÷" => text.push('/'),
            "×" => text.push('*'),
            "−" => text.push('-'),
            "AND" => text.push('&'),
            "OR" => text.push('|'),
            "XOR" => text.push('^'),
            "NOT" => *text = format!("~({text})"),
            "ROL" | "ROR" => {
                if let Some(n) = eval::programmer(text, self.base, self.bits) {
                    let high = self.bits - 1;
                    let rotated = if word == "ROL" { (n << 1) | (n >> high) } else { (n >> 1) | (n << high) };
                    *text = display(rotated & (u64::MAX >> (64 - self.bits)), self.base);
                }
            }
            "1/x" => *text = format!("1/({text})"),
            "x²" => *text = format!("({text})^2"),
            "√" if self.mode == 0 => {
                if let Some(n) = self.answer.parse::<f64>().ok().filter(|n| *n >= 0.) {
                    *text = n.sqrt().to_string();
                } else {
                    self.answer = tr("실수 범위를 벗어나요", "Outside the real numbers").to_owned();
                    return;
                }
            }
            "√" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "ln" | "log" | "abs" | "exp" => {
                let name = if word == "√" { "sqrt" } else { word };
                if text.is_empty() || text.ends_with(['+', '-', '*', '/', '(', '^']) {
                    text.push_str(name);
                    text.push('(');
                } else {
                    *text = format!("{name}({text})");
                }
            }
            _ => text.push_str(word),
        }
        self.evaluate(false);
    }

    fn command(&mut self, cx: &mut Context, id: u64) {
        match id {
            0..=4 => {
                self.mode = id as usize;
                self.solved = false;
            }
            30 => self.radians = !self.radians,
            31 => self.memory = 0.,
            32 => self.expressions[self.mode] = self.memory.to_string(),
            33 | 34 => {
                if let Ok(value) = self.answer.parse::<f64>() {
                    self.memory += value * if id == 33 { 1. } else { -1. };
                }
            }
            35 => {
                let rows = self
                    .history
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(i, (_, input, output))| (i as u64, format!("{input} = {output}")))
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    cx.notice(tr("기록", "History"), tr("아직 계산 기록이 없어요.", "No calculations yet."));
                } else if let Some(index) = cx.menu(&rows.iter().map(|(i, s)| (*i, s.as_str())).collect::<Vec<_>>()) {
                    let (mode, input, _) = &self.history[index as usize];
                    self.mode = *mode;
                    self.expressions[self.mode] = input.clone();
                }
            }
            36 => cx.copy(&self.answer),
            40..=43 => {
                let base = BASES[(id - 40) as usize];
                if let Some(n) = eval::programmer(&self.expressions[2], self.base, self.bits) {
                    self.expressions[2] = display(n, base);
                }
                self.base = base;
            }
            44 => self.bits = if self.bits == 8 { 64 } else { self.bits / 2 },
            50 => {
                self.expressions[3] = Local::now().date_naive().to_string();
                self.end_date = false;
                self.calendar = None;
            }
            51 => {
                std::mem::swap(&mut self.expressions[3], &mut self.second);
                self.calendar = None;
            }
            52 => {
                if let Some(day) = cx.prompt(tr("더할 일수", "Days to add"), "0", false) {
                    self.second = day;
                }
            }
            53 | 54 => {
                self.end_date = id == 54;
                self.calendar = None;
            }
            55 => self.calendar = self.month().checked_sub_months(Months::new(1)),
            56 => self.calendar = self.month().checked_add_months(Months::new(1)),
            101..=131 if self.mode == 3 => {
                if let Some(date) = self.month().with_day((id - 100) as u32) {
                    if self.end_date {
                        self.second = date.to_string();
                    } else {
                        self.expressions[3] = date.to_string();
                        self.end_date = true;
                    }
                    self.calendar = None;
                }
            }
            60 => {
                let groups = GROUPS.iter().enumerate().map(|(i, (ko, en, _))| (i as u64, tr(ko, en))).collect::<Vec<_>>();
                if let Some(i) = cx.menu(&groups) {
                    self.group = i as usize;
                    self.from = 0;
                    self.to = 1;
                }
            }
            61 | 62 => {
                let choices = GROUPS[self.group].2.iter().enumerate().map(|(i, name)| (i as u64, *name)).collect::<Vec<_>>();
                if let Some(i) = cx.menu(&choices) {
                    if id == 61 {
                        self.from = i as usize;
                    } else {
                        self.to = i as usize;
                    }
                }
            }
            63 => std::mem::swap(&mut self.from, &mut self.to),
            id if id >= PAD => {
                if let Some(word) = self.pad().get((id - PAD) as usize) {
                    self.press(word);
                }
                return;
            }
            _ => return,
        }
        self.evaluate(false);
    }

    fn selected_date(&self) -> Option<NaiveDate> {
        let value = if self.end_date { &self.second } else { &self.expressions[3] };
        value.trim().parse().ok()
    }

    fn month(&self) -> NaiveDate {
        self.calendar.or_else(|| self.selected_date()).unwrap_or_else(|| Local::now().date_naive()).with_day(1).unwrap()
    }

    fn draw_calendar(&self, ui: &mut Ui<'_>, area: Rect) {
        let h = (area.h / 8.).min(42.);
        if h < 16. {
            return;
        }
        let w = area.w / 7.;
        let cell = |row: u32, col: u32| Rect::new(area.x + w * col as f32, area.y + h * row as f32, w - 3., h - 2.);
        let month = self.month();
        let selected = self.selected_date();
        ui.button(cell(0, 0), 55, "‹");
        ui.button(cell(0, 6), 56, "›");
        let label = month.format("%Y-%m").to_string();
        ui.canvas.text(
            &label,
            Rect::new(area.x + w, area.y, w * 5., h),
            Style::new(14., Weight::Semibold).aligned(Align::Center),
            ui.theme.ink,
        );
        for (col, (ko, en)) in
            [("월", "Mon"), ("화", "Tue"), ("수", "Wed"), ("목", "Thu"), ("금", "Fri"), ("토", "Sat"), ("일", "Sun")]
                .into_iter()
                .enumerate()
        {
            ui.canvas.text(
                tr(ko, en),
                cell(1, col as u32),
                Style::new(12., Weight::Regular).aligned(Align::Center),
                ui.theme.ink_soft,
            );
        }
        for day in 1..=31 {
            let Some(date) = month.with_day(day) else { break };
            let index = month.weekday().num_days_from_monday() + day - 1;
            ui.tab(cell(2 + index / 7, index % 7), 100 + u64::from(day), &day.to_string(), selected == Some(date));
        }
    }
}

impl Tool for Calculator {
    fn title(&self) -> String {
        tr("계산기", "Calculator").to_owned()
    }
    fn size(&self) -> (i32, i32) {
        (490, 590)
    }

    fn draw(&mut self, ui: &mut Ui<'_>) {
        // A date difference includes the day label in the active language.
        if self.mode == 3
            && let Some(answer) = self.value()
        {
            self.answer = answer;
        }
        let area = ui.area.inset(8., 6.);
        let cell = |row: f32, x: usize, n: usize| {
            Rect::new(area.x + x as f32 * area.w / n as f32, area.y + row, area.w / n as f32 - 3., 29.)
        };
        for (i, label) in [
            tr("표준", "Standard"),
            tr("공학용", "Scientific"),
            tr("프로그래머", "Programmer"),
            tr("날짜", "Date"),
            tr("단위", "Units"),
        ]
        .iter()
        .enumerate()
        {
            ui.tab(cell(0., i, 5), i as u64, label, self.mode == i);
        }
        let entry = Rect::new(area.x, area.y + 40., area.w, 34.);
        if self.mode != 3 {
            ui.field(entry, ENTRY, &self.expressions[self.mode], "0");
        }
        let result_y = match self.mode {
            3 => {
                let pick = Rect { w: 95., ..entry };
                ui.tab(pick, 53, tr("시작일", "From"), !self.end_date);
                ui.tab(pick.moved(0., 42.), 54, tr("종료일", "To"), self.end_date);
                let field = Rect { x: entry.x + 100., w: entry.w - 100., ..entry };
                ui.field(field, ENTRY, &self.expressions[3], "YYYY-MM-DD");
                ui.field(field.moved(0., 42.), SECOND, &self.second, tr("날짜 또는 더할 일수", "Date or days to add"));
                for (i, label) in [tr("오늘", "Today"), tr("바꾸기", "Swap"), tr("일수 더하기", "Add days")].iter().enumerate()
                {
                    ui.button(cell(122., i, 3), 50 + i as u64, label);
                }
                157.
            }
            4 => {
                let (ko, en, units) = GROUPS[self.group];
                for (i, label) in [tr(ko, en), units[self.from], units[self.to], "⇄"].iter().enumerate() {
                    ui.button(cell(84., i, 4), 60 + i as u64, label);
                }
                120.
            }
            _ => 77.,
        };
        let out = Rect::new(area.x + 5., area.y + result_y, area.w - 10., 50.);
        let size = (out.w / (self.answer.chars().count().max(1) as f32 * 0.63)).clamp(14., 31.);
        ui.canvas.text(&self.answer, out, Style::new(size, Weight::Semibold).tabular().aligned(Align::Right), ui.theme.ink);
        ui.hit(out, 36, &self.answer);
        if self.mode == 3 {
            self.draw_calendar(ui, Rect::new(area.x, out.bottom() + 5., area.w, area.bottom() - out.bottom() - 5.));
            return;
        }
        let top = if self.mode == 2 {
            let n = eval::programmer(&self.expressions[2], self.base, self.bits);
            for (i, (base, name)) in BASES.into_iter().zip(["HEX", "DEC", "OCT", "BIN"]).enumerate() {
                let text = n.map(|v| display(v, base)).unwrap_or_default();
                ui.tab(cell(130., i, 5), 40 + i as u64, name, self.base == base);
                if self.base == base {
                    ui.canvas.text(
                        &text,
                        entry.moved(0., 120.),
                        Style::new(12., Weight::Regular).fixed().aligned(Align::Right),
                        ui.theme.ink_soft,
                    );
                }
            }
            ui.button(cell(130., 4, 5), 44, &format!("{} bit", self.bits));
            195.
        } else if self.mode == 4 {
            178.
        } else {
            let labels = [if self.radians { "RAD" } else { "DEG" }, "MC", "MR", "M+", "M−", tr("기록", "History")];
            let skip = usize::from(self.mode == 0);
            for (i, label) in labels.iter().enumerate().skip(skip) {
                ui.button(cell(130., i - skip, 6 - skip), 30 + i as u64, label);
            }
            167.
        };
        let cols = if matches!(self.mode, 1 | 2) { 6 } else { 4 };
        let pad = self.pad();
        let rows = pad.len().div_ceil(cols);
        let h = (area.h - top) / rows as f32;
        if h < 9. {
            return;
        }
        for (i, &word) in pad.iter().enumerate() {
            let mut button = cell(top + (i / cols) as f32 * h, i % cols, cols);
            button.h = h - 3.;
            if self.mode == 2
                && word.len() == 1
                && let Some(n) = word.chars().next().and_then(|c| c.to_digit(16))
                && n >= self.base
            {
                ui.canvas.text(word, button, Style::new(13., Weight::Regular).aligned(Align::Center), ui.theme.ink_faint);
            } else if word == "=" {
                ui.tab(button, PAD + i as u64, word, true);
            } else {
                ui.button(button, PAD + i as u64, word);
            }
        }
    }

    fn event(&mut self, cx: &mut Context, event: Event) {
        match event {
            Event::Click(id) | Event::Double(id) => {
                cx.blur();
                self.command(cx, id);
            }
            Event::Input(id, text) => {
                if self.mode == 3 {
                    self.end_date = id == SECOND;
                    self.calendar = None;
                }
                if id == SECOND {
                    self.second = text;
                } else {
                    self.expressions[self.mode] = text;
                }
                self.solved = false;
                self.evaluate(false);
            }
            Event::Submit(_) | Event::Key(13) => {
                cx.blur();
                self.evaluate(true);
            }
            Event::Key(8) => self.press("⌫"),
            Event::Key(27) => self.press("AC"),
            Event::Key(67) if cx.ctrl => cx.copy(&self.answer),
            Event::Key(86) if cx.ctrl => {
                if let Some(text) = cx.paste() {
                    self.press(&text);
                }
            }
            Event::Text(text) => self.press(&text),
            _ => {}
        }
    }
}

#[test]
fn every_offered_unit_is_understood() {
    for (_, _, group) in GROUPS {
        for (&from, &to) in group.iter().zip(group.iter().cycle().skip(1)) {
            let query = format!("1 {from} to {to}");
            assert!(eval::units("1", from, to).is_some(), "{query}");
        }
    }
}

#[test]
#[ignore = "offscreen renderer"]
fn preview() {
    let mut app = Calculator { base: 16, bits: 64, to: 1, second: "2028-01-01".into(), ..Default::default() };
    for (mode, text) in ["0.1+0.2", "sin(30)+sqrt(4)^3", "FF&0F", "2027-12-31", "125"].into_iter().enumerate() {
        app.mode = mode;
        app.expressions[mode] = text.into();
        app.evaluate(false);
        crate::frame::preview(&mut app, &format!("calculator-{mode}"), 490, 590);
    }
}
