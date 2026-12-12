# WinUI button accessibility, 2026-12-12

Custom icon/text buttons had no UI Automation Name. The shared button factory now exposes the same localized text that it displays, allowing screen readers and native UI automation to identify the action.

Validation: native Release x64 GUI build completed with zero warnings/errors. Only the installed Dev `Trames.WinUI.dll` was overlaid; the tested CLI SHA-256 remained `b9f6d8d42601ceeb736f3ffb818766f8e5153af3a0b9819e4d46f32fd27bc714`. New GUI DLL SHA-256: `c1a2cd94e37506a8edc2291d92a4e4ea73eb133b87116d12d7f8272eb7bb6d82`.

Actual native UIA verification: start from an empty real Dev data path, find the localized New Environment button, create Alpine in the GUI, start it in the GUI, and execute an exact nonce through the installed CLI. All these assertions passed. The runner then restored the original Dev directory, configuration hashes and directory identity. Native Terminal typing remains an explicit unbound assertion, so the complete onboarding row remains blocked rather than passed. No package-installer claim.

A failed runner attempt launched the GUI under a Task Scheduler job, which rejected the resident process CREATE_BREAKAWAY_FROM_JOB. Launching the GUI through Explorer, matching the normal desktop entry, resolved that fixture restriction. No backend process flags were changed.

Evidence is retained in the release QA root repository, `target/release-qa-full-windows-first-launch-explorer-20261212/`; previous failed attempts and their UIA trees remain available. Stable was not modified.
