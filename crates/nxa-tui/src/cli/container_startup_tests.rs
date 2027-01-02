use super::*;
use std::future::{Future, poll_fn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;

#[tokio::test]
async fn readiness_preserves_the_frontend_and_enables_explicit_submit() {
    use crossterm::event::{KeyCode, KeyModifiers};

    let (release_prepare, prepare_gate) = std::sync::mpsc::channel();
    let mut release_prepare = Some(release_prepare);
    let mut front = Frontend::new(SessionId::new("startup-ui").unwrap());
    let mut typed = false;
    let prepared = prepare_container_with_progress(
        move || {
            prepare_gate.recv_timeout(Duration::from_secs(5)).unwrap();
            build_runtime()
        },
        &mut front,
        async |front| {
            if !typed {
                typed = true;
                for code in [KeyCode::Char('q'), KeyCode::Char('u'), KeyCode::Enter] {
                    assert!(
                        !handle_key_with_runtime(
                            front,
                            None,
                            KeyEvent::new(code, KeyModifiers::NONE)
                        )
                        .await
                    );
                }
                front.state.caret_left();
                front.state.open_help();
            }
            Ok(false)
        },
        |front, message| {
            assert!(front.state.help_open());
            assert_eq!(front.state.composer(), "qu");
            front.state.set_toast(message.to_owned(), TOAST_TTL);
            let area = ratatui::layout::Rect::new(0, 0, 100, 30);
            let mut buffer = ratatui::buffer::Buffer::empty(area);
            render(&mut front.state, area, &mut buffer, front.focus);
            let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("nxa"));
            assert!(!text.contains("Container startup"));
            if let Some(release) = release_prepare.take() {
                release.send(()).unwrap();
            }
            Ok(())
        },
    )
    .await
    .unwrap();
    let (runtime, _streams) = prepared.expect("preparation succeeds without quitting");
    assert_eq!(front.state.composer(), "qu");
    assert!(front.state.help_open());
    assert_eq!(front.focus, Focus::Composer);
    assert_eq!(front.request_counter, 0, "readiness never auto-submits");
    assert!(front.state.active_run().is_none());
    front.state.dismiss_overlay();
    front.state.composer_type('x');
    assert_eq!(front.state.composer(), "qxu", "caret position is retained");
    assert!(
        !handle_key(
            &mut front,
            &runtime,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        )
        .await
    );
    assert_eq!(front.request_counter, 1);
    assert!(front.state.composer().is_empty());
}

struct Resource {
    cleanup_started: Option<tokio::sync::oneshot::Sender<()>>,
    release_cleanup: std::sync::mpsc::Receiver<()>,
    cleaned: Arc<AtomicBool>,
}

impl Drop for Resource {
    fn drop(&mut self) {
        let _ = self.cleanup_started.take().unwrap().send(());
        self.release_cleanup
            .recv_timeout(Duration::from_secs(5))
            .expect("test must release cleanup");
        self.cleaned.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn startup_io_failures_wait_for_preparation_and_cleanup() {
    for fail_input in [true, false] {
        let (release_prepare, prepare_gate) = std::sync::mpsc::channel();
        let (cleanup_started, cleanup_observed) = tokio::sync::oneshot::channel();
        let (release_cleanup, cleanup_gate) = std::sync::mpsc::channel();
        let cleaned = Arc::new(AtomicBool::new(false));
        let resource = Resource {
            cleanup_started: Some(cleanup_started),
            release_cleanup: cleanup_gate,
            cleaned: Arc::clone(&cleaned),
        };
        let mut input_calls = 0;
        let mut draw_calls = 0;
        let mut ui = ();
        let mut startup = Box::pin(prepare_container_with_progress(
            move || {
                prepare_gate.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(resource)
            },
            &mut ui,
            async |_| {
                input_calls += 1;
                assert_eq!(input_calls, 1, "input stops after terminal failure");
                if fail_input {
                    Err(io::Error::other("input failed"))
                } else {
                    Ok(false)
                }
            },
            |_, _| {
                draw_calls += 1;
                assert_eq!(draw_calls, 1, "drawing stops after terminal failure");
                Err(io::Error::other("draw failed"))
            },
        ));

        poll_fn(|cx| {
            assert!(startup.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert!(!cleaned.load(Ordering::SeqCst));
        release_prepare.send(()).unwrap();
        tokio::select! {
            _ = &mut startup => panic!("startup returned before cleanup completed"),
            started = cleanup_observed => started.unwrap(),
        }
        poll_fn(|cx| {
            assert!(startup.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert!(!cleaned.load(Ordering::SeqCst));
        release_cleanup.send(()).unwrap();
        let error = match startup.await {
            Err(error) => error,
            Ok(_) => panic!("terminal error was lost"),
        };
        assert_eq!(
            error.to_string(),
            if fail_input {
                "input failed"
            } else {
                "draw failed"
            }
        );
        assert!(cleaned.load(Ordering::SeqCst));
        assert_eq!(draw_calls, usize::from(!fail_input));
    }
}

#[tokio::test]
async fn cleanup_draw_failure_still_waits_for_resource_drop() {
    let (cleanup_started, cleanup_observed) = tokio::sync::oneshot::channel();
    let (release_cleanup, cleanup_gate) = std::sync::mpsc::channel();
    let (draw_failed, failure_observed) = tokio::sync::oneshot::channel();
    let mut draw_failed = Some(draw_failed);
    let cleaned = Arc::new(AtomicBool::new(false));
    let resource = Resource {
        cleanup_started: Some(cleanup_started),
        release_cleanup: cleanup_gate,
        cleaned: Arc::clone(&cleaned),
    };
    let mut ui = ();
    let mut startup = Box::pin(prepare_container_with_progress(
        move || Ok(resource),
        &mut ui,
        async |_| Ok(true),
        |_, message| {
            assert!(draw_failed.is_some(), "drawing stops after failure");
            if message.contains("Cleaning up") {
                draw_failed.take().unwrap().send(()).unwrap();
                Err(io::Error::other("cleanup draw failed"))
            } else {
                Ok(())
            }
        },
    ));
    tokio::select! {
        _ = &mut startup => panic!("startup returned before cleanup completed"),
        failed = failure_observed => failed.unwrap(),
    }
    cleanup_observed.await.unwrap();
    poll_fn(|cx| {
        assert!(startup.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert!(!cleaned.load(Ordering::SeqCst));
    release_cleanup.send(()).unwrap();
    match startup.await {
        Err(error) => assert_eq!(error.to_string(), "cleanup draw failed"),
        Ok(_) => panic!("terminal error was lost"),
    }
    assert!(cleaned.load(Ordering::SeqCst));
}

#[tokio::test]
async fn startup_failure_after_input_failure_preserves_both_errors() {
    let (release_prepare, prepare_gate) = std::sync::mpsc::channel();
    let mut ui = ();
    let mut startup = Box::pin(prepare_container_with_progress::<(), _>(
        move || {
            prepare_gate.recv_timeout(Duration::from_secs(5)).unwrap();
            Err(io::Error::new(io::ErrorKind::NotFound, "image missing"))
        },
        &mut ui,
        async |_| Err(io::Error::other("input failed")),
        |_, _| panic!("must not draw after input failure"),
    ));
    poll_fn(|cx| {
        assert!(startup.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    release_prepare.send(()).unwrap();
    let error = startup.await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(
        error.to_string(),
        "image missing; terminal I/O also failed: input failed"
    );
}
