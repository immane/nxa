use super::*;
use nxa_config::tui_settings::ClipboardMode;
use std::cell::Cell;

#[test]
fn clipboard_modes_call_only_the_selected_backends() {
    for (mode, system_ok, expected_system, expected_osc, expected_result) in [
        (ClipboardMode::Auto, true, true, false, true),
        (ClipboardMode::Auto, false, true, true, true),
        (ClipboardMode::System, false, true, false, false),
        (ClipboardMode::Osc52, false, false, true, true),
        (ClipboardMode::Disabled, true, false, false, false),
    ] {
        let system_called = Cell::new(false);
        let osc_called = Cell::new(false);
        let result = copy_with(
            "selection",
            mode,
            |_| {
                system_called.set(true);
                system_ok
            },
            |_| {
                osc_called.set(true);
                true
            },
        );
        assert_eq!(result, expected_result);
        assert_eq!(system_called.get(), expected_system);
        assert_eq!(osc_called.get(), expected_osc);
    }
    assert!(!copy_with(
        "",
        ClipboardMode::Auto,
        |_| panic!("empty copy"),
        |_| panic!("empty copy")
    ));
}

#[test]
fn disabled_mouse_leaves_presentation_untouched() {
    let mut front = Frontend::new(SessionId::new("preferences").unwrap());
    let mut settings = nxa_config::TuiSettings::default();
    settings.input.mouse_capture = false;
    front.state.set_settings(settings).unwrap();
    front.state.composer_type('x');
    assert!(!handle_mouse(
        &mut front,
        MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: crossterm::event::KeyModifiers::NONE,
        }
    ));
    assert_eq!(front.state.composer(), "x");
}

#[test]
fn wheel_distance_and_copy_on_select_are_configurable() {
    let mut front = Frontend::new(SessionId::new("preferences").unwrap());
    let mut settings = nxa_config::TuiSettings::default();
    settings.input.scroll_lines = 7;
    settings.input.copy_on_select = false;
    front.state.set_settings(settings).unwrap();
    for _ in 0..30 {
        front.state.notice("history");
    }
    front.state.set_viewport(80, 5);
    let event = |kind| MouseEvent {
        kind,
        column: 0,
        row: 0,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    assert!(handle_mouse(&mut front, event(MouseEventKind::ScrollUp)));
    assert_eq!(front.state.scrollback(), 7);
    front.state.composer_type('x');
    front.state.begin_composer_selection(0);
    front.state.extend_composer_selection(1);
    assert!(handle_mouse(
        &mut front,
        event(MouseEventKind::Up(MouseButton::Left))
    ));
    assert!(front.state.text_selection().is_some());
    assert!(front.state.toast().is_none());
}
