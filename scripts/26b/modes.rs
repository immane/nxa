// Measurement overlay inside nxa-tools::exec. Only the fixed fixture can run.
impl SandboxedExecutor {
    pub fn probe_local_mode(mode: &str) -> bool {
        let root = Path::new(".");
        let argv = ["/usr/bin/printenv", "NXA_26B_MARKER"];
        let mut command = match mode {
            "strict" | "development" => {
                let Ok(executor) = (if mode == "strict" {
                    Self::unprobed(root)
                } else {
                    Self::development(root)
                }) else {
                    return false;
                };
                if !executor.sandbox_available() {
                    return false;
                }
                let Ok(prepared) = executor.prepare_command(&argv, None, CommandMode::Exec) else {
                    return false;
                };
                prepared.command
            }
            "unrestricted" => {
                let mut native = Command::new(argv[0]);
                native.args(&argv[1..]).current_dir(root);
                native
            }
            _ => return false,
        };
        let Ok(output) = command.output() else {
            return false;
        };
        if mode == "unrestricted" {
            output.status.success() && output.stdout == b"fixture\n"
        } else {
            output.status.code() == Some(1) && output.stdout.is_empty() && output.stderr.is_empty()
        }
    }
}
