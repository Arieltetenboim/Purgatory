//! Narrow OS clipboard adapter for TextBox V1. Keeps arboard out of control logic.
#![allow(dead_code)]

/// Testable clipboard surface used by textbox cut/copy/paste.
pub(crate) trait UiClipboard {
    fn get_text(&mut self) -> Option<String>;
    fn set_text(&mut self, text: &str) -> bool;
}

/// In-memory clipboard for unit tests and headless fixtures.
#[derive(Clone, Debug, Default)]
pub(crate) struct MemoryClipboard {
    pub text: Option<String>,
}

impl UiClipboard for MemoryClipboard {
    fn get_text(&mut self) -> Option<String> {
        self.text.clone()
    }

    fn set_text(&mut self, text: &str) -> bool {
        self.text = Some(text.to_owned());
        true
    }
}

/// Production clipboard via arboard. Failures are soft (return None/false).
pub(crate) struct SystemClipboard {
    inner: Option<arboard::Clipboard>,
}

impl SystemClipboard {
    pub(crate) fn new() -> Self {
        Self {
            inner: arboard::Clipboard::new().ok(),
        }
    }
}

impl UiClipboard for SystemClipboard {
    fn get_text(&mut self) -> Option<String> {
        self.inner.as_mut()?.get_text().ok()
    }

    fn set_text(&mut self, text: &str) -> bool {
        let Some(clipboard) = self.inner.as_mut() else {
            return false;
        };
        clipboard.set_text(text.to_owned()).is_ok()
    }
}
