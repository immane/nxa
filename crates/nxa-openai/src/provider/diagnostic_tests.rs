use super::*;

#[test]
fn provider_diagnostics_never_write_to_a_terminal() {
    let mut output = Vec::new();
    diagnostic_to(
        format_args!("nxa-openai: context discovery"),
        &mut output,
        true,
    );
    diagnostic_to(
        format_args!("nxa-openai: provider attempt failed"),
        &mut output,
        true,
    );
    assert!(output.is_empty());
    diagnostic_to(format_args!("metadata"), &mut output, false);
    assert_eq!(output, b"metadata\n");
}
