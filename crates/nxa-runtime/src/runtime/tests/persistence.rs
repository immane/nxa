#[test]
fn restored_history_only_replays_images_with_durable_provider_output() {
    use super::*;
    let session = SessionId::new("images").unwrap();
    let rejected = RunId::new("rejected-image").unwrap();
    let answered = RunId::new("answered-image").unwrap();
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aG1sAAAAASUVORK5CYII=";
    let image = nxa_core::provider::ImageInput::new("image/png", png).unwrap();
    let rejected_item =
        ModelContextItem::user_image("rejected prompt".into(), image.clone()).unwrap();
    let answered_item = ModelContextItem::user_image("answered prompt".into(), image).unwrap();
    let response = ModelContextItem::assistant_text("answer", "answer").unwrap();
    let record = |sequence, run: &RunId, item| {
        nxa_core::store::SourceRecord::new(session.clone(), sequence, run.clone(), item).unwrap()
    };
    let records = [
        record(1, &answered, answered_item.clone()),
        record(2, &answered, response.clone()),
        record(3, &rejected, rejected_item.clone()),
    ];
    assert_eq!(
        restored_image_history(&records),
        [
            answered_item,
            response,
            ModelContextItem::user_text("rejected prompt").unwrap(),
        ]
    );
    assert_eq!(records[2].item(), &rejected_item);
}
