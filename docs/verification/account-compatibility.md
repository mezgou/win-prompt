# Live account compatibility

Use this record for the [final candidate](../ROADMAP.md#stable-release-checklist). A version probe or a signed-out smoke test alone cannot establish quota ownership.

## Safe setup

1. Use a disposable Windows profile, an isolated Codex home, a signed CLI and a dedicated test account. Use only approved test workspaces. Keep personal sessions and other clients out of this profile. Signing in changes the session shared by clients using that home.
2. Start with both permissions off. Choose **Connect to Codex**, check the folder and confirm. Check the active workspace and its limits in the official account UI immediately before and after **Refresh**. Compare locally, including reset times in the same time zone. Leave the row pending if ownership or a value cannot be verified.
3. Check the widget, tray and UI Automation descriptions after each transition. Record only a short outcome such as “previous quota cleared”. Omit identifiers, paths, credentials, links, balances, exact usage, screenshots, logs and raw messages. Never inspect authentication files or generate usage to force a case.

## Candidate record

Copy this block for each build pair. Repeat a row for each tested configuration. Record the exact builds, actual method availability, observed behavior, evidence type and UTC date. **Pending** means untested. Only a completed live case supports a compatibility claim.

| Candidate commit | Fixture revision | Windows 11 build (x64) | CLI build |
| --- | --- | --- | --- |
| Pending | Pending | Pending | Pending |

The [optional methods](../architecture/04-codex.md#normalize-a-successful-read) are **limits** (`account/rateLimits/read`) and **activity** (`account/usage/read`, only on request). The method and evidence columns describe the planned check until an observation is recorded.

| Provider | Sign-in method | Optional methods | Case and expected behavior | Observed behavior | Evidence type | UTC date |
| --- | --- | --- | --- | --- | --- | --- |
| `openai` | Signed out | Skipped | No browser on refresh. Only an explicit sign-in can start login. | Pending | UI observation | Pending |
| `openai` | ChatGPT browser | Limits after login | Cancel queued and active attempts. Late replies show no quota. A fresh successful attempt rechecks the owner. | Pending | UI sequence | Pending |
| `openai` | Existing ChatGPT session | Limits | Zero windows. Show no invented percentage or reset. | Pending | Local comparison | Pending |
| `openai` | Existing ChatGPT session | Limits | One window. Match its duration, remaining percentage and reset, including weekly-only service. | Pending | Local comparison | Pending |
| `openai` | Existing ChatGPT session | Limits | Multiple windows. Match each bucket and reset separately. At expiry recheck without a local refill. | Pending | Local comparison | Pending |
| `openai` | Existing ChatGPT session | Limits | Credits only. Distinguish balance, zero, unlimited and available resets. | Pending | Local comparison | Pending |
| `openai` | ChatGPT | Activity unavailable | A missing activity method leaves verified limits intact. | Pending | UI comparison | Pending |
| `openai` | ChatGPT | Limits unavailable | A missing limits method leaves requested activity usable and clears old quotas. | Pending | UI comparison | Pending |
| `openai` | ChatGPT | Limits and activity | Switch workspaces in Codex, then refresh. Clear old values even on failure. Retain stale limits only for a reverified user and workspace. | Pending | Before and after | Pending |
| `openai` | Expired or signed out | Skipped | Refresh clears quota and activity without launching a browser. | Pending | Before and after | Pending |
| `openai` | ChatGPT | Limits | Disconnect during refresh. Late results stay hidden and independently enabled local history remains available. | Pending | UI sequence | Pending |
| `openai` | API key | Skipped | No ChatGPT limits or browser prompt. | Pending | UI observation | Pending |
| Custom or gateway required | Managed | Skipped | Stop at the provider check. No subscription reads or login. | Pending | UI observation | Pending |

## Cleanup

Cancel outstanding sign-in and disconnect WinPrompt. Confirm account values disappear and Codex remains signed in if it was signed in before disconnect. History requires separate consent. If enabled with synthetic records, verify it survives disconnect, then **Disable and clear** and wait for cleanup. Exit WinPrompt and verify its child is gone. End the test session through Codex and discard only the disposable profile.
