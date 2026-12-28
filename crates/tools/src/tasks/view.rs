use super::table::{Cell, Key, percent};
use super::{History, PAGES, Page, Tasks};
use crate::frame::{Align, Icon, Rect, Style, Ui, Weight, tr};
use std::collections::HashMap;

pub(super) const TABS: u64 = 10;
pub(super) const MENU: u64 = 20;
pub(super) const SEARCH: u64 = 21;
pub(super) const CLEAR: u64 = 22;
pub(super) const PAUSE: u64 = 23;
pub(super) const RUN: u64 = 24;
pub(super) const MORE: u64 = 25;
pub(super) const PRIMARY: u64 = 26;
pub(super) const SCROLL: u64 = 27;
pub(super) const PREV: u64 = 28;
pub(super) const NEXT: u64 = 29;
pub(super) const ALL: u64 = 30;
pub(super) const GROUPING: u64 = 31;
pub(super) const HEADER: u64 = 100;
pub(super) const ROW: u64 = 1000;
const HEIGHT: f32 = 29.;

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Self::Processes => tr("프로세스", "Processes"),
            Self::Performance => tr("성능", "Performance"),
            Self::Startup => tr("시작 앱", "Startup apps"),
            Self::Users => tr("사용자", "Users"),
            Self::Details => tr("세부 정보", "Details"),
            Self::Services => tr("서비스", "Services"),
        }
    }

    pub(super) fn columns(self) -> Vec<(&'static str, f32)> {
        let name = tr("이름", "Name");
        let status = tr("상태", "Status");
        let session = tr("세션", "Session");
        let memory = tr("작업 집합", "Working set");
        let disk = tr("디스크", "Disk");
        let network = tr("네트워크", "Network");
        match self {
            Self::Processes => vec![
                (name, 210.),
                ("PID", 74.),
                ("CPU", 78.),
                (memory, 110.),
                (disk, 115.),
                (network, 115.),
                (tr("GPU 최고", "Peak GPU"), 98.),
            ],
            Self::Details => vec![
                (name, 164.),
                ("PID", 64.),
                ("PPID", 64.),
                (session, 76.),
                ("CPU", 68.),
                (tr("CPU 시간", "CPU time"), 82.),
                (memory, 104.),
                (tr("전용 메모리", "Private"), 96.),
                (tr("스레드", "Threads"), 81.),
                (tr("핸들", "Handles"), 80.),
                (tr("기본 우선순위", "Base priority"), 112.),
            ],
            Self::Startup => vec![
                (name, 190.),
                (status, 112.),
                (tr("위치", "Source"), 135.),
                (tr("범위", "Scope"), 120.),
                (tr("경로 또는 ID", "Path or ID"), 270.),
            ],
            Self::Services => vec![(name, 200.), (tr("표시 이름", "Display name"), 315.), (status, 135.), ("PID", 82.)],
            Self::Users => vec![
                (tr("사용자", "User"), 176.),
                (status, 115.),
                (session, 83.),
                (tr("프로세스", "Processes"), 92.),
                ("CPU", 78.),
                (memory, 110.),
                (disk, 115.),
                (network, 115.),
            ],
            Self::Performance => vec![],
        }
    }
}

impl Tasks {
    fn tabs(&self, ui: &mut Ui<'_>, area: Rect) {
        let right = area.right();
        let pause = if self.page == Page::Startup {
            tr("새로 고침", "Refresh")
        } else if self.paused {
            tr("업데이트 재개", "Resume")
        } else {
            tr("일시 정지", "Pause")
        };
        ui.button(Rect::new(right - 89., area.y, 89., area.h), PAUSE, pause);
        ui.button(Rect::new(right - 199., area.y, 104., area.h), RUN, tr("새 작업 실행", "Run new task"));
        let space = area.w - 210.;
        if space < 545. {
            ui.button(Rect::new(area.x, area.y, space, area.h), MENU, &format!("{}  ⌄", self.page.title()));
        } else {
            let weights = [94., 108., 102., 72., 82., 84.];
            let mut x = area.x;
            let scale = (space / weights.iter().sum::<f32>()).min(1.18);
            for (index, page) in PAGES.iter().enumerate() {
                let width = weights[index] * scale;
                ui.tab(Rect::new(x, area.y, width, area.h), TABS + index as u64, page.title(), *page == self.page);
                x += width;
            }
        }
    }

    fn toolbar(&self, ui: &mut Ui<'_>, area: Rect, summary: bool) {
        let mut right = area.right();
        if self.table.selected.is_some() {
            right -= 86.;
            ui.button(Rect::new(right, area.y, 86., area.h), MORE, tr("더 보기  ⋯", "More  ⋯"));
            right -= 6.;
            if area.w >= 510.
                && let Some(primary) = self.primary()
            {
                right -= 126.;
                ui.button(Rect::new(right, area.y, 126., area.h), PRIMARY, primary);
                right -= 10.;
            }
        }
        if self.page == Page::Processes {
            let label = if self.table.flat { tr("그룹으로 보기", "Group by app") } else { tr("그룹 풀기", "Ungroup") };
            if right - area.x >= 380. {
                right -= 112.;
                ui.button(Rect::new(right, area.y, 112., area.h), GROUPING, label);
            } else {
                right -= 32.;
                ui.icon_button(Rect::new(right, area.y, 32., area.h), GROUPING, Icon::Group, label);
            }
            right -= 6.;
        }
        if !self.table.search.is_empty() || self.table.session.is_some() {
            right -= 36.;
            ui.icon_button(Rect::new(right, area.y, 36., area.h), CLEAR, Icon::Close, tr("필터 지우기", "Clear filter"));
            right -= 5.;
        }
        let hint = match self.page {
            Page::Processes => tr("앱 이름, #PID, session:1    Ctrl+F", "App name, #PID, session:1    Ctrl+F"),
            Page::Details => tr("이름, PID 또는 세션 찾기    Ctrl+F", "Find a name, PID or session    Ctrl+F"),
            _ => tr("목록에서 찾기    Ctrl+F", "Find in list    Ctrl+F"),
        };
        let width = (right - area.x).min(360.);
        let scope = self.table.session.map(|id| format!("{} {id}", tr("세션", "Session")));
        ui.field(Rect::new(area.x, area.y, width, area.h), SEARCH, &self.table.search, scope.as_deref().unwrap_or(hint));
        let left = area.x + width + 10.;
        if summary && right - left >= 140. {
            let tip = if self.history.focus.is_some() {
                tr("Esc로 그래프 접기", "Esc to collapse graph")
            } else {
                tr("그래프를 눌러 확대", "Click a graph to expand")
            };
            ui.canvas.text(
                tip,
                Rect::new(left, area.y, right - left, area.h),
                Style::new(12., Weight::Regular),
                ui.theme.ink_soft,
            );
        } else if !summary && right - left >= 164. && matches!(self.page, Page::Processes | Page::Details | Page::Users) {
            let memory = self
                .sample
                .memory
                .and_then(|(used, total)| {
                    (total > 0).then(|| format!("{} {:.0}%", tr("메모리", "Memory"), used as f64 * 100. / total as f64))
                })
                .unwrap_or_default();
            let usage = format!("CPU {}   {memory}", percent(self.sample.cpu));
            ui.canvas.text(
                &usage,
                Rect::new(left, area.y, right - left, area.h),
                Style::new(12., Weight::Medium).tabular(),
                ui.theme.ink_soft,
            );
        }
    }

    fn list(&mut self, ui: &mut Ui<'_>, area: Rect) -> bool {
        let columns = self.page.columns();
        let table = &mut self.table;
        let width = area.w - 12.;
        let mut layout = Vec::new();
        let mut remaining = width;
        let min_name = columns[0].1.min(width * 0.48);
        if columns.iter().map(|f| f.1).sum::<f32>() <= width {
            table.offset = 0;
        }
        let mut more = false;
        for (index, (_, target)) in columns.iter().enumerate().skip(table.offset + 1) {
            if remaining - min_name < *target && !layout.is_empty() {
                more = true;
                break;
            }
            let w = target.min(remaining - min_name);
            layout.push((index, w));
            remaining -= w;
        }
        layout.insert(0, (0, remaining));
        let mut x = area.x;
        for &(i, w) in &layout {
            let rect = Rect::new(x, area.y, w, HEIGHT);
            let mark = if table.sort == i { if table.reverse { "  ↓" } else { "  ↑" } } else { "" };
            let title = format!("{}{mark}", columns[i].0);
            let t = ui.theme;
            ui.hit(rect, HEADER + i as u64, &title);
            if rect.contains(ui.point) || ui.focused == Some(HEADER + i as u64) {
                ui.canvas.round(rect, 5., t.hover);
            }
            let color = if table.sort == i { t.accent } else { t.ink_soft };
            let numeric = numeric(self.page, i);
            let style = Style::new(12., Weight::Semibold).aligned(if numeric { Align::Right } else { Align::Left });
            ui.canvas.text(&title, rect.inset(7., 0.), style, color);
            x += w;
        }
        let top = area.y + HEIGHT + 3.;
        ui.canvas.fill(Rect::new(area.x, top - 3., area.w, 1.), ui.theme.line);
        table.visible = (((area.bottom() - top) / HEIGHT).floor().max(1.)) as usize;
        table.first = table.first.min(table.rows.len().saturating_sub(table.visible));
        let mut hits = HashMap::new();
        let rows = &table.rows[table.first..table.rows.len().min(table.first + table.visible)];
        self.icons.visible(ui.hwnd, rows);
        for (slot, row) in rows.iter().enumerate() {
            let rect = Rect::new(area.x, top + slot as f32 * HEIGHT, width, HEIGHT - 1.);
            let id = table.hits.iter().find_map(|(&id, k)| (*k == row.key).then_some(id)).unwrap_or_else(|| {
                table.next_id += 1;
                ROW + table.next_id
            });
            hits.insert(id, row.key.clone());
            let strings: Vec<String> = layout.iter().map(|(i, _)| row.cells[*i].format()).collect();
            let selected = table.selected.as_ref() == Some(&row.key);
            let ink = ui.row_surface(rect, id, &strings.join(", "), selected);
            let group = matches!(row.key, Key::Group(..));
            let mut x = rect.x;
            for (&(i, width), text) in layout.iter().zip(&strings) {
                let mut cell = Rect::new(x, rect.y, width, rect.h).inset(7., 0.);
                x += width;
                if i == 0
                    && let Some(source) = &row.icon
                {
                    if self.page == Page::Processes && !table.flat {
                        if group {
                            let arrow = if table.expanded.contains(&row.key) { Icon::Down } else { Icon::Right };
                            ui.canvas.icon(arrow, Rect::new(cell.x - 3., cell.y + 6., 16., 16.), 1.5, ink);
                        }
                        let indent = if row.nested { 29. } else { 14. };
                        cell.x += indent;
                        cell.w -= indent;
                    }
                    let icon = Rect::new(cell.x, cell.y + 4., 20., 20.);
                    if let Some(image) = self.icons.get(source) {
                        ui.canvas.app_icon(image, icon);
                    } else {
                        ui.canvas.icon(Icon::App, icon.inset(1., 1.), 1.4, ui.theme.ink_soft);
                    }
                    cell.x += 27.;
                    cell.w -= 27.;
                }
                let number = numeric(self.page, i);
                if !selected && let Some(value) = heat(&row.cells[i], self.sample.memory) {
                    ui.canvas.round(cell.inset(-4., 2.), 4., ui.theme.accent.alpha(value));
                }
                let style = if number {
                    Style::new(12.5, Weight::Regular).aligned(Align::Right).tabular()
                } else {
                    Style::new(13., if group && i == 0 { Weight::Semibold } else { Weight::Regular })
                };
                if !cell.is_empty() {
                    ui.canvas.text(text, cell, style, ink);
                }
            }
        }
        table.hits = hits;
        if table.rows.is_empty() {
            let text = if self.loading {
                tr("목록을 읽고 있어요…", "Reading the list…")
            } else if self.error.is_some() {
                tr("목록을 불러오지 못했어요.", "Could not load the list.")
            } else {
                tr("표시할 항목이 없어요.", "No items to show.")
            };
            ui.canvas.text(
                text,
                Rect::new(area.x, top, area.w, area.bottom() - top),
                Style::new(14., Weight::Regular).aligned(Align::Center),
                ui.theme.ink_soft,
            );
        }
        ui.scrollbar(
            Rect::new(area.right() - 11., top, 11., area.bottom() - top),
            SCROLL,
            table.first,
            table.visible,
            table.rows.len(),
        );
        more
    }

    fn footer(&self, ui: &mut Ui<'_>, mut area: Rect, more: bool, all: bool) {
        if more || self.table.offset > 0 {
            let mut arrow = |id, text| {
                area.w -= 36.;
                ui.button(Rect::new(area.right(), area.y, 32., area.h), id, text);
            };
            if more {
                arrow(NEXT, "→");
            }
            if self.table.offset > 0 {
                arrow(PREV, "←");
            }
        }
        if all {
            area.w -= 100.;
            ui.button(Rect::new(area.right() + 5., area.y, 95., area.h), ALL, tr("전체 그래프", "All graphs"));
        }
        let color = if self.error.is_some() { ui.theme.danger } else { ui.theme.ink_soft };
        let summary = if self.busy {
            tr("작업 중…", "Working…").into()
        } else if let Some(error) = &self.error {
            error.clone()
        } else if self.page == Page::Performance {
            tr(
                "최근 60초  ·  디스크와 네트워크는 실행 중인 프로세스 합계",
                "Last 60 s  ·  Disk and network total the running processes",
            )
            .to_owned()
        } else if self.page == Page::Processes {
            let note = if self.table.flat {
                tr("개별 프로세스  ·  Ctrl+G로 그룹 전환", "Individual processes  ·  Ctrl+G to group")
            } else if area.w < 470. {
                tr("이름과 세션별 그룹", "Grouped by name and session")
            } else {
                tr("이름과 세션별 그룹  ·  GPU는 그룹 내 최댓값", "Grouped by name and session  ·  Peak GPU within each group")
            };
            let total = self.sample.rows.len();
            if self.table.search.trim().is_empty() {
                format!("{} {total}    ·    {note}", tr("프로세스", "Processes"))
            } else {
                format!(
                    "{} {}    ·    {} {total}",
                    tr("표시 행", "Shown rows"),
                    self.table.rows.len(),
                    tr("전체 프로세스", "All processes")
                )
            }
        } else if self.page == Page::Startup && !self.complete {
            tr("일부 패키지 앱을 읽지 못했어요.", "Some packaged apps could not be read.").into()
        } else {
            format!(
                "{}  {}   ·   {}",
                self.page.title(),
                self.table.rows.len(),
                tr("선택한 항목에서 오른쪽 클릭으로 더 보기", "Right-click a row for more actions")
            )
        };
        ui.canvas.text(&summary, area.inset(3., 0.), Style::new(12., Weight::Regular), color);
    }

    pub(super) fn paint(&mut self, ui: &mut Ui<'_>) {
        if self.table.language != Some(trellis_words::Language::current()) {
            self.rebuild();
        }
        let area = ui.area.inset(12., 6.);
        self.tabs(ui, Rect::new(area.x, area.y, area.w, 30.));
        let footer = Rect::new(area.x, area.bottom() - 25., area.w, 25.);
        let mut inner = Rect::new(area.x, area.y + 38., area.w, area.h - 66.);
        let mut more = false;
        if self.page == Page::Performance {
            self.history.draw(ui, inner, &self.sample);
        } else {
            let summary = self.page == Page::Processes && inner.w >= 640. && inner.h >= 305.;
            self.toolbar(ui, Rect::new(inner.x, inner.y, inner.w, 30.), summary);
            inner.y += 36.;
            inner.h -= 36.;
            if summary {
                let height = if self.history.focus.is_some() { 136. } else { 58. };
                let strip = Rect::new(inner.x, inner.y, inner.w, height);
                if self.history.focus.is_some() {
                    self.history.draw(ui, strip, &self.sample);
                } else {
                    self.history.summary(ui, strip);
                }
                inner.y += height + 5.;
                inner.h -= height + 5.;
            }
            more = self.list(ui, inner);
        }
        let all = self.page == Page::Performance && self.history.focus.is_some() && !History::compact(inner);
        self.footer(ui, footer, more, all);
    }
}

fn numeric(page: Page, column: usize) -> bool {
    match page {
        Page::Processes | Page::Details => column > 0,
        Page::Users => column >= 2,
        Page::Services => column == 3,
        Page::Performance | Page::Startup => false,
    }
}

fn heat(cell: &Cell, memory: Option<(u64, u64)>) -> Option<f32> {
    let share = match *cell {
        Cell::Percent(Some(value)) => value,
        Cell::Memory(bytes) => bytes as f32 / memory?.1.max(1) as f32,
        _ => return None,
    };
    (share > 0.).then(|| 0.028 + 0.26 * share.min(1.).sqrt())
}
