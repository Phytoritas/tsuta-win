use super::*;
use crate::frame::Event::*;

const MENU: u64 = 1;
const UP: u64 = 2;
const PATH: u64 = 3;
const SEARCH: u64 = 4;
const GO: u64 = 5;
const REFRESH: u64 = 6;
const CANCEL: u64 = 7;
const ADD_KEY: u64 = 10;
const ADD: u64 = 11;
const EDIT: u64 = 12;
const RAW: u64 = 13;
const RENAME: u64 = 14;
const REMOVE: u64 = 15;
const UNDO: u64 = 16;
const PERMISSIONS: u64 = 17;
const IMPORT: u64 = 18;
const EXPORT: u64 = 19;
const LOAD: u64 = 20;
const UNLOAD: u64 = 21;
const COPY: u64 = 22;
const BACK: u64 = 23;

fn label(name: &str) -> &str {
    if name.is_empty() { tr("(기본값)", "(Default)") } else { name }
}

fn ask(cx: &Context, value: &Value, raw: bool) -> Result<Option<Value>> {
    let raw = raw || value.text().is_none();
    let initial = if raw { value::hex(&value.bytes) } else { value.text().unwrap() };
    let hint = if raw {
        tr("16진수 바이트", "Hex bytes")
    } else if value.kind == 7 {
        tr("한 줄에 하나씩", "One string per line")
    } else if value.number().is_some() {
        tr("10진수 또는 0x로 시작하는 16진수", "Decimal or hexadecimal with 0x")
    } else {
        tr("문자열", "String")
    };
    cx.prompt(&format!("{} · {hint}", value.label()), &initial, raw || value.number().is_none())
        .map(|s| Value::parse(value.kind, &s, raw))
        .transpose()
}

impl Editor {
    fn menu(&mut self, cx: &mut Context) -> Result<()> {
        if self.hits.is_some() && !self.tree_focus {
            let mut choices = vec![(BACK, tr("키로 돌아가기", "Back to key"))];
            if self.hits.as_ref().is_some_and(|h| !h.is_empty()) {
                choices.insert(0, (EDIT, tr("위치 열기", "Open location")));
                choices.insert(1, (COPY, tr("키 경로 복사", "Copy key path")));
            }
            if self.stop.is_some() {
                choices.push((CANCEL, tr("찾기 중지", "Stop search")));
            }
            if let Some(command) = command_menu(cx, Window::Registry, choices) {
                self.command(cx, command)?;
            }
            return Ok(());
        }
        let mut items = vec![
            (ADD_KEY, tr("새 키", "New key")),
            (ADD, tr("새 값", "New value")),
            (EDIT, tr("값 편집", "Edit value")),
            (RAW, tr("바이트 편집", "Edit bytes")),
            (RENAME, tr("이름 바꾸기", "Rename")),
            (REMOVE, tr("삭제", "Delete")),
            (COPY, tr("복사", "Copy")),
            (PERMISSIONS, tr("사용 권한", "Permissions")),
            (IMPORT, tr("가져오기", "Import")),
            (EXPORT, tr("내보내기", "Export")),
            (LOAD, tr("하이브 로드", "Load hive")),
            (UNLOAD, tr("하이브 언로드", "Unload hive")),
        ];
        if !self.undo.is_empty() {
            items.insert(0, (UNDO, tr("실행 취소", "Undo")));
        }
        if let Some(id) = command_menu(cx, Window::Registry, items) {
            self.command(cx, id)?;
        }
        Ok(())
    }

    fn new_value(&mut self, cx: &Context) -> Result<()> {
        let items: Vec<_> = value::TYPES.iter().enumerate().map(|(i, s)| (i as u64 + 1, *s)).collect();
        let Some(choice) = cx.menu(&items) else { return Ok(()) };
        let kind = (choice - 1) as u32;
        let Some(name) = cx.prompt(tr("값 이름 · 기본값은 비워 두세요", "Name · leave blank for default"), "", false)
        else {
            return Ok(());
        };
        let number = matches!(kind, 4 | 5 | 11);
        let value = Value::parse(kind, if number { "0" } else { "" }, false)?;
        if let Some(value) = ask(cx, &value, false)? {
            let previous = self.values.iter().find(|v| v.0.to_lowercase() == name.to_lowercase()).map(|v| v.1.clone());
            if previous.is_some()
                && !cx.confirm(
                    tr("기존 값을 바꿀까요?", "Replace the existing value?"),
                    &format!("{}\n{}", self.path.full(), label(&name)),
                )
            {
                return Ok(());
            }
            self.apply(cx, vec![Edit::Replace(self.path.clone(), name, previous, Some(value))], self.path.clone());
        }
        Ok(())
    }

    fn command(&mut self, cx: &mut Context, id: u64) -> Result<()> {
        if self.busy {
            return Ok(());
        }
        let path = if self.tree_focus && matches!(id, REMOVE | RENAME | COPY | PERMISSIONS | EXPORT | UNLOAD | ADD_KEY) {
            self.keys.get(self.side.selected).map_or_else(|| self.path.clone(), |v| v.0.clone())
        } else {
            self.path.clone()
        };
        let selected = self.values.get(self.rows.selected);
        if self.hits.is_some()
            && !self.tree_focus
            && matches!(id, EDIT | COPY | RAW | REMOVE | RENAME | ADD | ADD_KEY | PERMISSIONS)
        {
            if let Some(hit) = self.hits.as_ref().and_then(|h| h.get(self.rows.selected)) {
                if id == COPY {
                    cx.copy(&hit.key.full());
                } else {
                    self.tree_focus = hit.name.is_none();
                    self.browse(cx, (*hit.key).clone(), hit.name.clone());
                }
            }
            return Ok(());
        }
        match id {
            MENU => self.menu(cx)?,
            GO => self.search(cx),
            BACK => self.browse(cx, self.path.clone(), None),
            CANCEL => {
                self.cancel();
                self.state = State::Stopped;
            }
            PATH => self.browse(cx, Path::parse(&self.address)?, None),
            UP => {
                if let Some(parent) = path.parent() {
                    self.browse(cx, parent, None);
                }
            }
            REFRESH => self.browse(cx, path, None),
            COPY => {
                if let Some((_, v)) = selected
                    && !self.tree_focus
                {
                    cx.copy(&v.display());
                } else {
                    cx.copy(&path.full());
                }
            }
            UNDO => {
                if let Some(mut journal) = self.undo.pop() {
                    self.busy = true;
                    self.work.run(cx, move || {
                        let result = journal.undo();
                        let mut current = path;
                        while let Some(parent) = current.parent() {
                            if current.list().is_ok() {
                                break;
                            }
                            current = parent;
                        }
                        Reply::Written(journal, result, current)
                    });
                }
            }
            ADD_KEY => {
                if let Some(name) = cx.prompt(tr("새 키 이름", "New key name"), "", false) {
                    let key = path.child(&name)?;
                    self.apply(cx, vec![Edit::Create(key.clone())], key);
                }
            }
            ADD => self.new_value(cx)?,
            EDIT | RAW => {
                if let Some((name, v)) = selected
                    && let Some(new) = ask(cx, v, id == RAW)?
                {
                    self.apply(cx, vec![Edit::Replace(path.clone(), name.clone(), Some(v.clone()), Some(new))], path);
                }
            }
            RENAME if self.tree_focus => {
                let parent = path.parent().ok_or_else(key::bad_name)?;
                if let Some(name) = cx.prompt(tr("키 이름", "Key name"), path.name(), false) {
                    let target = parent.child(&name)?;
                    self.apply(cx, vec![Edit::Rename(path, name)], target);
                }
            }
            RENAME => {
                if let Some((old, v)) = selected
                    && let Some(name) = cx.prompt(tr("값 이름", "Value name"), old, false)
                {
                    if self.values.iter().any(|v| v.0.to_lowercase() == name.to_lowercase()) {
                        return Err(key::changed());
                    }
                    self.apply(
                        cx,
                        vec![
                            Edit::Replace(path.clone(), name, None, Some(v.clone())),
                            Edit::Replace(path.clone(), old.clone(), Some(v.clone()), None),
                        ],
                        path,
                    );
                }
            }
            REMOVE if self.tree_focus => {
                let parent = path.parent().ok_or_else(key::bad_name)?;
                if cx.confirm(tr("이 키와 하위 키를 삭제할까요?", "Delete this key and its subkeys?"), &path.full()) {
                    self.apply(cx, vec![Edit::Remove(path)], parent);
                }
            }
            REMOVE => {
                if let Some((name, old)) = selected
                    && cx.confirm(tr("값을 삭제할까요?", "Delete this value?"), &format!("{}\n{}", path.full(), label(name)))
                {
                    self.apply(cx, vec![Edit::Replace(path.clone(), name.clone(), Some(old.clone()), None)], path);
                }
            }
            PERMISSIONS => {
                let old = permissions::read(&path)?;
                if let Some(text) = cx.prompt(tr("사용 권한 · SDDL", "Permissions · SDDL"), &old, true)
                    && old != text
                    && cx.confirm(tr("사용 권한을 바꿀까요?", "Change permissions?"), &path.full())
                {
                    self.apply(cx, vec![Edit::Permissions(path.clone(), old, text)], path);
                }
            }
            IMPORT => {
                if let Some(file) = cx.open_file("reg") {
                    self.import(cx, vec![file]);
                }
            }
            EXPORT => {
                if let Some(file) = cx.save_file("reg", "Registry.reg") {
                    self.busy = true;
                    self.work.run(cx, move || Reply::Exported(file::export(&file, vec![path])));
                }
            }
            LOAD | UNLOAD => {
                let (key, file, target) = if id == LOAD {
                    let Some(file) = cx.open_file("") else { return Ok(()) };
                    let Some(name) = cx.prompt(tr("하이브 경로 · HKLM 또는 HKU", "Hive key under HKLM or HKU"), "HKU\\", false)
                    else {
                        return Ok(());
                    };
                    let key = Path::parse(&name)?;
                    (key.clone(), Some(file), key)
                } else {
                    let parent = path.parent().ok_or_else(key::bad_name)?;
                    (path, None, parent)
                };
                let title = if id == LOAD {
                    tr("하이브를 로드할까요?", "Load hive?")
                } else {
                    tr("하이브를 언로드할까요?", "Unload hive?")
                };
                if cx.confirm(title, &key.full()) {
                    self.busy = true;
                    self.work
                        .run(cx, move || Reply::Written(Journal::default(), permissions::hive(&key, file.as_deref()), target));
                }
            }
            _ => (),
        }
        Ok(())
    }

    fn act(&mut self, cx: &mut Context, event: Event) -> Result<()> {
        let double = matches!(event, Double(_));
        let right = matches!(event, Right(_));
        match event {
            Start => {
                self.replies(cx);
                let files = std::mem::take(&mut self.imports);
                self.import(cx, files);
            }
            Tick => self.replies(cx),
            _ if self.busy => (),
            Drop(files) => self.import(cx, files),
            Click(i) | Double(i) | Right(i) if i >= SECOND => {
                self.rows.show((i - SECOND) as usize);
                self.tree_focus = false;
                if double {
                    self.command(cx, EDIT)?;
                }
                if right {
                    self.menu(cx)?;
                }
            }
            Click(i) | Double(i) | Right(i) if i >= FIRST => {
                self.tree_focus = true;
                if let Some((path, _, _)) = self.keys.get((i - FIRST) as usize) {
                    self.browse(cx, path.clone(), None);
                    if right {
                        self.menu(cx)?;
                    }
                }
            }
            Click(PATH | SEARCH) => (),
            Click(id) => self.command(cx, id)?,
            Input(PATH, text) => self.address = text,
            Input(SEARCH, text) => self.query = text,
            Submit(id) => {
                cx.blur();
                self.command(cx, if id == SEARCH { GO } else { id })?;
            }
            Wheel(n) if cx.point.x < self.tree_width => self.side.wheel(n),
            Wheel(n) => self.rows.wheel(n),
            Scroll(SIDE_SCROLL, first) => self.side.first = first,
            Scroll(SCROLL, first) => self.rows.first = first,
            Key(0x46) if cx.ctrl => cx.focus(SEARCH),
            Key(0x4c) if cx.ctrl => cx.focus(PATH),
            Key(0x1b) if self.hits.is_some() => self.browse(cx, self.path.clone(), None),
            Key(0x74) => self.command(cx, REFRESH)?,
            Key(_) if matches!(cx.focused, Some(PATH | SEARCH)) => (),
            Key(0x5a) if cx.ctrl => self.command(cx, UNDO)?,
            Key(0x43) if cx.ctrl => self.command(cx, COPY)?,
            Key(0x2e) => self.command(cx, REMOVE)?,
            Key(0x71) => self.command(cx, RENAME)?,
            Key(8 | 0x25) => self.command(cx, UP)?,
            Key(9) => self.tree_focus = !self.tree_focus,
            Key(13 | 0x27) if self.tree_focus => {
                if let Some((path, _, _)) = self.keys.get(self.side.selected) {
                    self.browse(cx, path.clone(), None);
                }
            }
            Key(13) => self.command(cx, EDIT)?,
            Key(code) if self.tree_focus => {
                self.side.key(code, self.keys.len());
            }
            Key(code) => {
                self.rows.key(code, self.hits.as_ref().map_or(self.values.len(), Vec::len));
            }
            _ => (),
        }
        Ok(())
    }
}

impl Tool for Editor {
    fn prefetch(&mut self, cx: &Context) {
        self.browse(cx, self.path.clone(), None);
    }
    fn title(&self) -> String {
        tr("레지스트리 편집기", "Registry Editor").into()
    }
    fn event(&mut self, cx: &mut Context, event: Event) {
        if let Err(e) = self.act(cx, event) {
            failed(cx, &e);
        }
    }
    fn can_close(&mut self, _: &mut Context) -> bool {
        !self.busy
    }

    fn draw(&mut self, ui: &mut Ui<'_>) {
        let area = ui.area.inset(10.0, 6.0);
        let rest = bar(ui, area, &[(MENU, tr("메뉴", "Menu"), 63.0), (UP, "↑", 32.0), (REFRESH, "↻", 32.0)]);
        let mut list = body(area);
        let (address, search) = if rest.w < 420.0 {
            let search = Rect::new(list.x, list.y, (list.w - 70.0).max(0.0), rest.h);
            list.y += BAR;
            list.h -= BAR;
            (rest, search)
        } else {
            let w = (rest.w * 0.3).min(230.0);
            let x = rest.right() - w - 70.0;
            (Rect::new(rest.x, rest.y, x - rest.x - 5.0, rest.h), Rect::new(x, rest.y, w, rest.h))
        };
        ui.field(address, PATH, &self.address, tr("경로", "Path"));
        ui.field(search, SEARCH, &self.query, tr("키, 값, 데이터 찾기", "Find keys, values, data"));
        let button = Rect::new(search.right() + 5.0, search.y, 65.0, rest.h);
        if self.stop.is_some() {
            ui.button(button, CANCEL, tr("중지", "Stop"));
        } else {
            ui.button(button, GO, tr("찾기", "Find"));
        }
        let side = Rect::new(list.x, list.y, (list.w * 0.34).min(380.0), list.h);
        self.tree_width = side.right();
        self.side.draw(ui, side, self.keys.len(), SIDE_SCROLL, |ui, r, i, selected| {
            let (path, depth, open) = &self.keys[i];
            let max_depth = ((side.w - 100.0) / 15.0) as usize;
            ui.tree(r, FIRST + i as u64, path.name(), (*depth).min(max_depth), Some(*open), selected);
        });
        let x = side.right() + 6.0;
        let w = (list.right() - x - 11.0).max(0.0);
        let rows = Rect::new(x, list.y + ROW, w + 11.0, list.h - ROW);
        let hits = self.hits.is_some();
        let first = if hits { tr("경로", "Path") } else { tr("이름", "Name") };
        let second = if hits { tr("이름", "Name") } else { tr("종류", "Type") };
        let a = w * if hits { 0.49 } else { 0.33 };
        let b = w * 0.24;
        let c = w - a - b;
        ui.label(Rect::new(x + 7.0, list.y, a, ROW), first);
        ui.label(Rect::new(x + a + 7.0, list.y, b, ROW), second);
        ui.label(Rect::new(x + a + b + 7.0, list.y, c, ROW), tr("데이터", "Data"));
        let n = self.hits.as_ref().map_or(self.values.len(), Vec::len);
        self.rows.draw(ui, rows, n, SCROLL, |ui, r, i, selected| {
            let id = SECOND + i as u64;
            if let Some(hits) = &self.hits {
                let h = &hits[i];
                ui.columns(r, id, &[(&h.key.full(), a), (h.name.as_deref().map_or("", label), b), (&h.text, c)], selected);
            } else {
                let (name, value) = &self.values[i];
                let kind = value.label();
                let kind = if b < 105.0 { kind.strip_prefix("REG_").unwrap_or(&kind) } else { &kind };
                ui.columns(r, id, &[(label(name), a), (kind, b), (&value.preview(c), c)], selected);
            }
        });
        let count = self.hits.as_ref().map_or(0, Vec::len);
        let label = if self.busy {
            tr("적용 중", "Working").to_owned()
        } else {
            match &self.state {
                State::Loading => tr("불러오는 중", "Loading").into(),
                State::Values => quantity(self.values.len(), "값", "value"),
                State::Searching => format!(
                    "{} · {}",
                    tr("레지스트리 전체에서 찾는 중", "Searching the registry"),
                    quantity(count, "결과", "result")
                ),
                State::Stopped => format!("{} · {}", tr("찾기를 멈췄어요", "Search stopped"), quantity(count, "결과", "result")),
                State::Results(stats) => format!(
                    "{} · {} · {}",
                    quantity(count, "결과", "result"),
                    quantity(stats.keys, "키", "key"),
                    quantity(stats.denied, "읽기 실패", "unreadable key")
                ),
                State::Saved => tr("저장했어요", "Saved").into(),
                State::Error(e) => e.clone(),
            }
        };
        status(ui, area, &label);
    }
}
