from pathlib import Path
import re

ui_debug = Path(r"C:\Users\Ariel\OneDrive\Desktop\Purgatory\textbox-v1-wt\apps\client\src\ui_debug.rs")
text = ui_debug.read_text(encoding="utf-8").replace(",,", ",")
text = re.sub(r"(1\.0),\s*\n\s*None\)\)", r"\1,\n            None,\n        ))", text)
ui_debug.write_text(text, encoding="utf-8")
print("ui_debug cleaned")

frontend = Path(
    r"C:\Users\Ariel\OneDrive\Desktop\Purgatory\textbox-v1-wt\apps\client\src\frontend_ui.rs"
)
text = frontend.read_text(encoding="utf-8")
needle = "    #[test]\n    fn frontend_login_focus_characters_backspace_and_length()"
if "frontend_login_ctrl_a_selects_and_ctrl_c_copies" in text:
    print("already present")
else:
    insert = """    #[test]
    fn frontend_login_ctrl_a_selects_and_ctrl_c_copies() {
        use crate::platform_clipboard::MemoryClipboard;
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut ui = FrontendUi::default();
        let mut login = String::new();
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("a".into()),
            Some("dev.local"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login, "dev.local");
        assert!(ui.username.selection().is_none());
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("a".into()),
            Some("a"),
            false,
            UiTextNav {
                shift: false,
                word: true,
            },
            None,
        );
        assert_eq!(ui.username.selection(), Some((0, login.chars().count())));
        let mut clip = MemoryClipboard::default();
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("c".into()),
            Some("c"),
            false,
            UiTextNav {
                shift: false,
                word: true,
            },
            Some(&mut clip),
        );
        assert_eq!(clip.text.as_deref(), Some("dev.local"));
        assert_eq!(login, "dev.local");
    }

"""
    if needle not in text:
        raise SystemExit("needle missing")
    frontend.write_text(text.replace(needle, insert + needle, 1), encoding="utf-8")
    print("inserted test")
