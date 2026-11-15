use crate::storage::StoredFile;
use makepad_widgets::*;

#[derive(Script, ScriptHook, Widget)]
pub struct StoredFileBrowser {
    #[deref]
    view: View,
    #[rust]
    rows: Vec<(String, String)>,
}

impl StoredFileBrowser {
    pub fn set_files(&mut self, cx: &mut Cx, files: Vec<StoredFile>) {
        self.rows = files
            .iter()
            .map(|file| {
                let contents = std::fs::read_to_string(&file.path).ok();
                calendar_row(file, contents.as_deref())
            })
            .collect();
        self.view.redraw(cx);
    }
}

impl Widget for StoredFileBrowser {
    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        while let Some(item) = self.view.draw_walk(cx, scope, walk).step() {
            let Some(mut list) = item.borrow_mut::<PortalList>() else {
                continue;
            };
            list.set_item_range(cx, 0, self.rows.len());
            while let Some(index) = list.next_visible_item(cx) {
                let Some((title, details)) = self.rows.get(index) else {
                    continue;
                };
                let row = list.item(cx, index, id!(CalendarFileRow));
                row.label(cx, ids!(file_title)).set_text(cx, title);
                row.label(cx, ids!(file_details)).set_text(cx, details);
                row.draw_all(cx, &mut Scope::empty());
            }
        }
        DrawStep::done()
    }

    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
    }
}

fn calendar_row(file: &StoredFile, contents: Option<&str>) -> (String, String) {
    if let Some(event) = contents.and_then(crate::ical_event_as_legacy_text) {
        if let Some((when, title)) = event.split_once(" | ") {
            return (title.to_string(), when.to_string());
        }
    }
    (
        file.name.clone(),
        format!("{} ? {} bytes", file.kind.label(), file.size),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> StoredFile {
        StoredFile {
            kind: crate::storage::FileKind::Calendar,
            name: "event.ics".into(),
            path: "event.ics".into(),
            size: 42,
        }
    }

    #[test]
    fn saved_calendar_rows_show_title_and_datetime() {
        assert_eq!(
            calendar_row(
                &file(),
                Some("DTSTART:20261101T093000\nSUMMARY:Breakfast\n")
            ),
            ("Breakfast".into(), "2026-11-01 09:30".into())
        );
    }

    #[test]
    fn unreadable_or_invalid_calendar_rows_keep_filename() {
        for contents in [None, Some("invalid calendar")] {
            assert_eq!(
                calendar_row(&file(), contents),
                ("event.ics".into(), "Calendar ? 42 bytes".into())
            );
        }
    }
}
