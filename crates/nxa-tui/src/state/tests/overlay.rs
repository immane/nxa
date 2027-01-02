use super::*;

#[test]
fn toast_shows_while_live_and_clears_on_expiry() {
    let mut state = AppState::new();
    assert_eq!(state.toast(), None);
    assert!(!state.poll_toast_expired(), "nothing to clear");
    state.set_toast("copied 3 chars", Duration::from_secs(3600));
    assert_eq!(state.toast(), Some("copied 3 chars"));
    assert!(!state.poll_toast_expired(), "a live toast stays");
    assert_eq!(state.toast(), Some("copied 3 chars"));
    state.set_toast("gone", Duration::ZERO);
    assert_eq!(state.toast(), None, "expired reads as absent");
    assert!(state.poll_toast_expired(), "expiry reports once");
    assert!(!state.poll_toast_expired(), "second poll is quiet");
    assert_eq!(state.toast(), None);
}
