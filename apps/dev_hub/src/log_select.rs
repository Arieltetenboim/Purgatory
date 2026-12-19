//! Row selection for Hub log consoles. Independent of egui so it can be tested.

use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogSelection {
    pub selected: BTreeSet<usize>,
    pub anchor: Option<usize>,
    fingerprints: Vec<String>,
}

impl LogSelection {
    pub fn sync_lines(&mut self, lines: &[String]) {
        if self.fingerprints == lines {
            self.clamp(lines.len());
            return;
        }
        self.selected = remap_selection(&self.fingerprints, lines, &self.selected);
        self.anchor = self.anchor.and_then(|old| {
            self.fingerprints.get(old).and_then(|text| {
                find_occurrence(lines, text, occurrence_of(&self.fingerprints, old))
            })
        });
        self.fingerprints = lines.to_vec();
        self.clamp(lines.len());
    }

    pub fn click(&mut self, index: usize, ctrl: bool, shift: bool, line_count: usize) {
        if index >= line_count {
            return;
        }
        if shift {
            let anchor = self.anchor.unwrap_or(index);
            let (start, end) = if anchor <= index {
                (anchor, index)
            } else {
                (index, anchor)
            };
            if !ctrl {
                self.selected.clear();
            }
            for i in start..=end {
                self.selected.insert(i);
            }
            if self.anchor.is_none() {
                self.anchor = Some(index);
            }
            return;
        }
        if ctrl {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
            self.anchor = Some(index);
            return;
        }
        self.selected.clear();
        self.selected.insert(index);
        self.anchor = Some(index);
    }

    pub fn selected_text(&self, lines: &[String]) -> String {
        self.selected
            .iter()
            .filter_map(|index| lines.get(*index).cloned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn clamp(&mut self, line_count: usize) {
        self.selected.retain(|index| *index < line_count);
        if self.anchor.is_some_and(|index| index >= line_count) {
            self.anchor = None;
        }
    }
}

pub fn remap_selection(
    old_lines: &[String],
    new_lines: &[String],
    selected: &BTreeSet<usize>,
) -> BTreeSet<usize> {
    let mut used = vec![false; new_lines.len()];
    let mut next = BTreeSet::new();
    for old_index in selected {
        let Some(text) = old_lines.get(*old_index) else {
            continue;
        };
        let occurrence = occurrence_of(old_lines, *old_index);
        if let Some(new_index) = find_occurrence_unused(new_lines, text, occurrence, &used) {
            used[new_index] = true;
            next.insert(new_index);
        }
    }
    next
}

fn occurrence_of(lines: &[String], index: usize) -> usize {
    let Some(text) = lines.get(index) else {
        return 0;
    };
    lines
        .iter()
        .take(index)
        .filter(|line| *line == text)
        .count()
}

fn find_occurrence(lines: &[String], text: &str, occurrence: usize) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.as_str() == text)
        .nth(occurrence)
        .map(|(index, _)| index)
}

fn find_occurrence_unused(
    lines: &[String],
    text: &str,
    occurrence: usize,
    used: &[bool],
) -> Option<usize> {
    let mut seen = 0;
    for (index, line) in lines.iter().enumerate() {
        if line != text || used[index] {
            continue;
        }
        if seen == occurrence {
            return Some(index);
        }
        seen += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn click_ctrl_and_shift_select_rows() {
        let mut sel = LogSelection::default();
        sel.click(1, false, false, 5);
        assert_eq!(sel.selected.iter().copied().collect::<Vec<_>>(), vec![1]);
        sel.click(3, true, false, 5);
        assert_eq!(sel.selected.iter().copied().collect::<Vec<_>>(), vec![1, 3]);
        sel.click(4, false, true, 5);
        assert_eq!(sel.selected.iter().copied().collect::<Vec<_>>(), vec![3, 4]);
    }

    #[test]
    fn selection_survives_appended_and_trimmed_logs() {
        let original = lines(&["a", "b", "c"]);
        let mut sel = LogSelection::default();
        sel.sync_lines(&original);
        sel.click(1, false, false, original.len());
        sel.sync_lines(&lines(&["a", "b", "c", "d"]));
        assert_eq!(sel.selected_text(&lines(&["a", "b", "c", "d"])), "b");

        sel.sync_lines(&lines(&["b", "c", "d"]));
        assert_eq!(sel.selected_text(&lines(&["b", "c", "d"])), "b");
    }

    #[test]
    fn copy_selected_joins_rows_in_order() {
        let src = lines(&["one", "two", "three"]);
        let mut sel = LogSelection::default();
        sel.click(2, false, false, 3);
        sel.click(0, true, false, 3);
        assert_eq!(sel.selected_text(&src), "one\nthree");
    }
}
