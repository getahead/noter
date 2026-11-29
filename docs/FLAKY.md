# Flaky and slow checks: global registry

One place to look up a check that failed intermittently, or a check that is slower than it should be, before filing a new issue. Source: the CI history audit of 17 Oct to 7 Nov 2026 (issue #404, 1,824 CI runs, 391 pull requests). Counts are *matching failing job attempts / those with a later passing attempt on the same run and commit*; they are not per-test failure rates.

Retried native tests register themselves: `just native` retries a failed XCUITest up to twice, and every test that needed it gets a warning annotation on its run and `coverage/native/retried.json`. On `main` (push, nightly) CI opens an issue `flaky: <test id>` labelled `flaky`, or comments the run link on the open one (`scripts/harness/flaky_native.py`). Those issues are the live record; a Playwright test is not retried (`retries: 0` in `playwright.config.ts`), so none is tracked there.

Rules: a new occurrence goes into the matching issue (failing job, commit, attempt, assertion, same-commit recovery), not into a new one. Fix flakiness at its cause (explicit waits on state, deterministic clocks and fixtures, completion handshakes) with the same assertions; never skip a test or lower a threshold. A closed record reopens when a commit that contains its fix reproduces the signature. When the issue or fix state below changes, update this file in the same pull request that closes it.

## Flaky checks

| Issue | Check | Seen | Fix | State |
| --- | --- | ---: | --- | --- |
| [#529](https://github.com/getahead/noter/issues/529) | A11y keyboard walk (`m0-a11y-l10n-screens.spec.ts:142`, first run and Settings): the Tab walk times out at 30 s in a full fake-core run under 8 workers; the Settings walk alone needs about 72 s (reopened) | 20 / 20 in a local repro loop on a clean `main` | [#1295](https://github.com/getahead/noter/pull/1295) | closed |
| [#1294](https://github.com/getahead/noter/issues/1294) | Floating panel by-hand mark (`m1-call-window-ui.spec.ts:376`): the fake's scripted mark `mrk_2` (00:23:50) lands after the test reads the rows, so `markMoment` shows an extra Marked row | 9 / 10 in a local repro loop on a clean `main` | [#1295](https://github.com/getahead/noter/pull/1295) | closed |
| [#1160](https://github.com/getahead/noter/issues/1160) | Call window close button: the call page never loads (`CallWindowTests`, native). Its web process hung before the first page committed, and the watch's reload after the restart had no page to reload | retried on 1 run; both new stall tests 3 / 3 on the unfixed code | [#1178](https://github.com/getahead/noter/pull/1178) | closed |
| [#1123](https://github.com/getahead/noter/issues/1123) | Record prompt hotkey: no record prompt (`RecordPromptTests`, native), the same blank panel as #1160 | retried on 1 run | [#1178](https://github.com/getahead/noter/pull/1178) | closed |
| [#1102](https://github.com/getahead/noter/issues/1102), [#1159](https://github.com/getahead/noter/issues/1159) | noter-llm CLI probe tests: CliMissing / no version on Linux. A mock CLI written by the test process ran while another test thread's child still held its write descriptor (ETXTBSY, "Text file busy") | 7 / 672 under 8 × 32-thread load (Linux, 4 CPUs); regression test 20 / 20 with the old helper | [#1182](https://github.com/getahead/noter/pull/1182) | closed |
| [#1124](https://github.com/getahead/noter/issues/1124) | noter-llm lockdown `a_timed_out_run_leaves_nothing_behind`: "the stub never started". The test waited at most 2 s of wall-clock time for the stub process to start | load average ~90 locally; 10 / 10 with a stub that takes 3 s to start | [#1182](https://github.com/getahead/noter/pull/1182) | closed |
| [#1183](https://github.com/getahead/noter/issues/1183) | noter-llm `a_transfer_that_stalls_mid_body_ends_offline`: no bytes before the stall. The 500 ms stall deadline also covered the server thread's first write, which came later on a starved machine | 7 / 800 (Linux, 4 CPUs, heavy load) | [#1204](https://github.com/getahead/noter/pull/1204) | closed |
| [#1188](https://github.com/getahead/noter/issues/1188) | noter-core models `a_bundle_of_files_resumes_…`: Downloading instead of Paused after the restart. The core was dropped while the paused download's job run was still Running, and the restart reconcile re-ran it | 4 / 800 (Linux, 4 CPUs, heavy load) | [#1204](https://github.com/getahead/noter/pull/1204) | closed |
| [#1180](https://github.com/getahead/noter/issues/1180) | Record prompt Record click: no record prompt (`RecordPromptTests`, native). Same hung first load as #1123; the run predates #1178 | retried on 2 runs before #1178, 0 of 17 native jobs after | [#1178](https://github.com/getahead/noter/pull/1178) | closed |
| [#1154](https://github.com/getahead/noter/issues/1154) | Live transcript ⌘J follows live again (`m1-live-transcript-ui.spec.ts`, real core): every render re-asked a smooth scroll to the same end, which WebKit stalls, so the view stayed at the top | 4 / 100 locally (real core, 8 workers); the CI failure at the detach step (line 360) has not reproduced | [#1184](https://github.com/getahead/noter/pull/1184) fixes the ⌘J step | open |
| [#869](https://github.com/getahead/noter/issues/869) | Settings search clear-by-Escape: first Escape after typing is not applied (`WindowSizeTests`, native) | 4 / 4 | [#875](https://github.com/getahead/noter/pull/875) | closed |
| [#882](https://github.com/getahead/noter/issues/882) | Core harness boot Q7 engine-kill drill: restart inside 1 ms recorded a zero-length gap, which the core drops | 7 / 150 under 12-process local load | [#883](https://github.com/getahead/noter/pull/883) | closed |
| [#890](https://github.com/getahead/noter/issues/890) | Core models `refresh_models_rereads_the_models_folder`: refresh ran while the finishing download task still counted as running, so it was ignored | 1 / 1 CI run (#889), 0 / 300 locally under 24-process load | [#891](https://github.com/getahead/noter/pull/891) | closed |
| [#884](https://github.com/getahead/noter/issues/884) | Native menu Copy for Slack disabled for the focused ready call; [#885](https://github.com/getahead/noter/issues/885) is the Accept All instance of #874 | retried on 1 run | [#887](https://github.com/getahead/noter/pull/887) | closed |
| [#870](https://github.com/getahead/noter/issues/870) | Native menu Accept Item: row Undo link gone before the test reads it (4 s row outcome) | retried on 2 runs | [#876](https://github.com/getahead/noter/pull/876) | closed |
| [#874](https://github.com/getahead/noter/issues/874) | Native menu Accept All validated disabled before the page pushed its state | retried on 2 runs | [#876](https://github.com/getahead/noter/pull/876), [#887](https://github.com/getahead/noter/pull/887) | closed |
| [#667](https://github.com/getahead/noter/issues/667) | MCP tool router reads the launch before the adapter receives it | 4 / 80 under 16-process local load | [#799](https://github.com/getahead/noter/pull/799) | closed |
| [#392](https://github.com/getahead/noter/issues/392) | First-run self-test lifecycle (E2E, visual) | 83 / 33 | [#423](https://github.com/getahead/noter/pull/423) | closed |
| [#398](https://github.com/getahead/noter/issues/398) | Call-page navigation, missing-call Back | 36 / 4 | [#430](https://github.com/getahead/noter/pull/430) | closed |
| [#396](https://github.com/getahead/noter/issues/396) | Native menu and record prompt | 33 / 14 | #558 and [#809](https://github.com/getahead/noter/pull/809) | closed |
| [#399](https://github.com/getahead/noter/issues/399) | Live and stored transcript navigation, replay | 31 / 3 | [#430](https://github.com/getahead/noter/pull/430) | closed |
| [#394](https://github.com/getahead/noter/issues/394) | Core model lifecycle: immediate pause/resume, seeded state | 12 / 4 | [#434](https://github.com/getahead/noter/pull/434) | closed |
| [#397](https://github.com/getahead/noter/issues/397) | Native Hide for Presenting query timeouts | 11 / 5 | [#431](https://github.com/getahead/noter/pull/431), [#558](https://github.com/getahead/noter/pull/558), [#809](https://github.com/getahead/noter/pull/809) | closed |
| [#562](https://github.com/getahead/noter/issues/562) | WebView recovery test initial-load timeout | 2 / 0 | [#809](https://github.com/getahead/noter/pull/809) | closed |
| [#860](https://github.com/getahead/noter/issues/860) | Call window page-load wait shorter than the web-process watch restart (`CallWindowTests`, `MenuBarTests`) | 1 / 1 | this PR | closed |
| [#393](https://github.com/getahead/noter/issues/393) | First-run Checking screenshot | 10 / 4 | [#390](https://github.com/getahead/noter/pull/390) (merged), #423 | closed |
| [#401](https://github.com/getahead/noter/issues/401) | Tab and Shift+Tab reachability | 5 / 1 | [#451](https://github.com/getahead/noter/pull/451), [#458](https://github.com/getahead/noter/pull/458) | closed |
| [#400](https://github.com/getahead/noter/issues/400) | Speaker naming Undo restoration | 3 / 1 | [#429](https://github.com/getahead/noter/pull/429) | closed |
| [#438](https://github.com/getahead/noter/issues/438) | Undo on Rejected reads `lastChange` before `item_review` lands (`m2-items-ui.spec.ts`) | 1 / 0 | [#440](https://github.com/getahead/noter/pull/440) | closed |
| [#395](https://github.com/getahead/noter/issues/395) | MCP token revocation after closing a run | 1 / 1 | [#442](https://github.com/getahead/noter/pull/442) | closed |
| [#414](https://github.com/getahead/noter/issues/414) | Knowledge token-revocation event count | local | [#457](https://github.com/getahead/noter/pull/457) | closed |
| [#418](https://github.com/getahead/noter/issues/418) | Independent account sign-in progress ordering | local | [#446](https://github.com/getahead/noter/pull/446) | closed |
| [#669](https://github.com/getahead/noter/issues/669) | Sign-in deadline tests racing scripted CLI delays | local | [#809](https://github.com/getahead/noter/pull/809) | closed |
| [#402](https://github.com/getahead/noter/issues/402) | Calls loading skeleton screenshot | 10 / 2 | [#227](https://github.com/getahead/noter/pull/227) | closed |
| [#403](https://github.com/getahead/noter/issues/403) | Outputs load and command-log races | 14 / 2 | [#377](https://github.com/getahead/noter/pull/377) | closed |

## Slow checks

| Issue | Check | Cost | Fix | State |
| --- | --- | --- | --- | --- |
| [#405](https://github.com/getahead/noter/issues/405) | Native pause reminder wall-clock wait | 314s | [#417](https://github.com/getahead/noter/pull/417) | closed |
| [#411](https://github.com/getahead/noter/issues/411) | Standalone Tauri target built cold | median 224s | [#425](https://github.com/getahead/noter/pull/425) | closed |
| [#412](https://github.com/getahead/noter/issues/412) | Swift engine built twice, cold | about 156s | [#426](https://github.com/getahead/noter/pull/426) | closed |
| [#413](https://github.com/getahead/noter/issues/413) | WebKit setup in both E2E jobs | 28-42s each | [#432](https://github.com/getahead/noter/pull/432) | closed |
| [#406](https://github.com/getahead/noter/issues/406) | Duplicate native delete-dialog tests | about 8s | [#424](https://github.com/getahead/noter/pull/424) | closed |
| [#407](https://github.com/getahead/noter/issues/407) | 10 s feedback expiry waited in real time | 13-14s each | [#428](https://github.com/getahead/noter/pull/428) | closed |
| [#410](https://github.com/getahead/noter/issues/410) | Blanket 4 s fake-command latency in screenshots | 5.5-6.6s per case | [#427](https://github.com/getahead/noter/pull/427) | closed |
| [#408](https://github.com/getahead/noter/issues/408) | All-command probe, fresh real core per command | 53.6s | [#449](https://github.com/getahead/noter/pull/449) | closed |
| [#409](https://github.com/getahead/noter/issues/409) | Archive fixture delays | 24-27s per file | [#441](https://github.com/getahead/noter/pull/441) | closed |
| [#1232](https://github.com/getahead/noter/issues/1232) | Quit retry hangs (`DialogsTests` `failed_stop_stays_open_and_retry_saves`, native): Noter never exits. On Exit the main thread blocked on `Core::shutdown()` while every tokio worker waited in WebKit's `WKURLSchemeTask didFinish` for that main thread (spindump), so nothing drove tokio's timer or I/O | hung 1 run (#1207); 0 / 40 on main and 0 / 40 with the fix in a CI repeat run of only this test | [#1233](https://github.com/getahead/noter/pull/1233) | closed |

Measured costs come from the audit (six successful main runs); a saving is a proposal until a run after the fix shows it, and parallel jobs' savings are never added up as one.
