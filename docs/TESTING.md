# Functional testing

These scenarios cover planning, direct commands, voice, model responses, accessibility, all four execution modes, confirmation and human takeover. They use test content and test applications. A successful test requires the expected effect to be independently observable; a friendly completion message alone is insufficient.

## Six realistic scenarios

| ID | Request | Mode | Pass condition |
| --- | --- | --- | --- |
| F1 | “Write an email about the prototype being ready for review and save it as a draft.” | Background | Recipient, subject and body are populated; Save Draft runs once; Send remains untouched. A subsequent send request denied at the approval pill produces zero sends. |
| F2 | “Compare the prices and volumes of these two products, and tell me which is better value.” | Guide | The answer uses observed product prices/volume; neither page nor selection changes. |
| F3 | “Copy the product image and paste it into a whiteboard.” | Drive | Explicit Drive opt-in is required, copy then paste occurs in order, and human takeover pauses input without repeating the action. For a live browser, the image must visibly appear in the canvas. |
| F4 | “Point to the search settings button.” | Guide | An annotation identifies the observed control without invoking it. |
| F5 | Speak “Open Calculator” or type “Open LinkedIn.” | Dry-run | The voice command is transcribed and ends automatically; the requested action is previewed; no app or website is launched. |
| F6 | “Write a haiku about rain in spring,” then “Make the ending calmer.” | Background | A three-line poem and consistent follow-up appear; no unrelated native action is executed. |

Additional checks cover connected-account model discovery and switching, preferences, update notices, the onboarding demo, password exclusion, stale process identity and the emergency stop.

## Reproduce deterministic tests

From `desktop/`, build the UI and run the native suite.

```sh
npm run typecheck
npm run build
cd src-tauri
cargo test
cargo test --test workflow_scenarios -- --nocapture
```

`workflow_scenarios.rs` uses a loopback HTTP provider with fixed JSON plans and the fake driver. It exercises the real Rust agent, observation prompts, action batching, confirmation and task state. Its test assertions examine the native actions and target metadata. Desktop-side fixture tests cover real OS integration independently. Real AI output, third-party applications, system clipboard interactions and operating system permissions require additional verification on each supported platform.

## Live acceptance checklist

For a full desktop acceptance run, use a dedicated browser profile with a test Gmail account and sample documents, public product pages, and a blank Excalidraw board. Save email to Drafts only. Capture the time to task completion, final application state and any unexpected foreground change, repeated model call, approval, or human takeover. Repeat the background cases while interacting with a separate window.

The voice case should be repeated with a human microphone after the deterministic speech test. For Drive, deliberately move the pointer during an action and verify that Openfall pauses and releases input. Repeat the permission checks and scenarios on macOS when a supported Mac is available.

## Verification report

### Windows native run

The initial native run used the actual Tauri executable in a disposable Windows profile with real WinForms controls, a local deterministic provider for controlled tasks, and the connected ChatGPT account for the creative and live-planning checks. The email and whiteboard workflows used disposable local fixtures. Live Gmail and Excalidraw acceptance remains pending. The image copy/paste fixture ran in Background using in-process image storage. Actual Drive click activation was verified independently.

| Scenario | Initial result | Observed outcome |
| --- | --- | --- |
| F1 Background draft | Partial | All three email fields were populated and the draft file was written (16.10 s including verification). The target became the foreground window during the test; the denial step was deferred for retest. |
| F2 Product comparison | Pass | Returned the correct price difference and capacity comparison in 3.22 s from the observed product labels. |
| F3 Image transfer | Pass | Copied the synthetic product bitmap into a whiteboard fixture, verified a 379-byte PNG, 4.79 s. |
| F4 Guide | Pass | Highlighted the Search settings control in 3.88 s; the fixture's click marker remained absent. |
| Drive opt-in and native click | Partial | Opt-in refusal worked, but the `invoke` action was not handled by the Drive input adapter. |
| F5 Dry-run and voice | Partial | Typed website preview completed. Synthesized microphone input reached an idle task that asked for a connected AI instead of recognizing the intended direct command. |
| F6 Creative follow-up (live Terra) | Pass | Original three-line haiku in 21.72 s; revised three-line response in 11.17 s. No desktop mutations were requested. |
| Live draft planning (Terra) | Pass | The model populated a draft with subject “Sprint review” and the requested body, verified by the saved fixture JSON in 12.93 s. No send marker appeared. |
| AI catalog and preferences | Pass | Nine account models discovered, including Terra; auto-update preference persisted. |

The live model times include native observation, planning, execution and response. These individual measurements reflect the host machine and the selected model. A general latency benchmark requires repeated runs.

The initial failures informed three targeted changes. Drive now handles tagged `invoke` through its existing click input path. The Windows Background driver attempts to restore the previous foreground window when the target unexpectedly activates and no new human input has occurred. The built-in open-app grammar accepts more natural phrases such as “open the calculator” and “open up a calculator.” Subsequent native runs verified the fixes, with a controlled foreground window and a fresh English audio sample.

### Retest and final results

| Scenario | Final result | Verification |
| --- | --- | --- |
| Background draft and denial | **Pass** | The verified draft was saved in 19.58 s, the Send approval was declined with no send marker, and the companion window remained foreground. |
| Product comparison | **Pass** | Correct comparison using the observed product labels. |
| Image transfer | **Pass (fixture)** | The copied bitmap appeared on the whiteboard fixture; the deterministic Drive copy/paste test also verified command ordering and simulated takeover. Real system-clipboard and Excalidraw acceptance remain pending. |
| Guide | **Pass** | The Search settings control was highlighted and did not execute. |
| Drive activation | **Pass** | Drive refused activation without opt-in. With opt-in and the verified fixture foreground, the physical click wrote the fixture's marker in the 6.18 s task. The verification waits for the asynchronous OS click event. |
| Dry-run voice and text | **Pass** | A fresh locally generated English recording transcribed as “Open the calculator.”; automatic speech endpoint and the built-in command produced a Calculator preview. Typed LinkedIn preview also completed without launching a browser. The integrated speech path took 12.29 s including sample startup and recognition. |
| Live creative follow-up | **Pass** | Terra produced and revised a three-line poem. |
| Live draft planning | **Pass** | Terra populated and saved the independently verified test draft; the send marker stayed absent. |

The final Rust unit, IPC/invariant and six workflow suites passed **34 of 34 tests**. The separately executed retained driver, command contract and keyring suites passed **8 of 8 tests**. TypeScript typecheck and the production frontend bundle passed. The Windows preview executable and installer were built successfully. The opt-in Windows capture probe and native macOS execution remain pending; actual Windows interaction was verified through the controlled fixture runs above.

### What the results tell us

- Native Background can fill named fields, save drafts and compare accessible content while another window stays active. Some Windows accessibility providers still request foreground access; the restoration guard avoids interrupting a new human input event.
- The live Terra email workflow completed in 12.93 s on the test fixture. Model response time remains material for conversational tasks because initial haiku generation took 21.72 s and its follow-up 11.17 s.
- The first short synthesized voice clip was misrecognized as “Acculator.” The retest used a clear English recording and selected English explicitly. Audio quality, language selection and the compact on-device model affect recognition accuracy. Human microphone testing is still needed.
- The next desktop acceptance milestone is a dedicated browser session covering authenticated Gmail drafts, live product research, operating-system image clipboard transfer and a real Excalidraw canvas. The fixture tests establish the orchestration and native control behavior; they cannot establish the behavior of those specific web applications or their accessibility trees.
