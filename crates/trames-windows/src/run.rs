// SPDX-License-Identifier: GPL-3.0-or-later
//! ELF, syscall state, memory and process scheduling remain original Runtime.
use std::ffi::OsString;
pub(super) fn run(args: &[OsString]) -> trames_whpx::Result<u8> {
    let error = |e: String| trames_whpx::Error(e);
    let path = args
        .first()
        .ok_or_else(|| error("usage: trames run <amd64-elf> [arguments...]".into()))?;
    let bytes = std::fs::read(path).map_err(|e| error(format!("read ELF: {e}")))?;
    let argv: Vec<String> = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .ok_or_else(|| error("guest arguments must be Unicode".into()))
        })
        .collect::<Result<_, _>>()?;
    let env = vec![
        "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
        "TERM=xterm-256color".into(),
        "LANG=C.UTF-8".into(),
    ];
    let mut runtime = trames_session::Runtime::<trames_whpx::Cpu>::load(&bytes, &argv, &env)
        .map_err(|e| error(e.to_string()))?;
    let mut output =
        super::console::Output::new().map_err(|e| error(format!("native console: {e}")))?;
    if output.is_terminal() {
        runtime
            .enable_terminal(Default::default())
            .map_err(|e| error(e.to_string()))?;
    }
    runtime
        .run(&mut output, u64::MAX)
        .map(|exit| exit.code)
        .map_err(|e| error(e.to_string()))
}
