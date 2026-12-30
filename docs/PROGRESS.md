# Release checkpoint

[Published releases](https://github.com/mezgou/win-prompt/releases) · [Open milestones](https://github.com/mezgou/win-prompt/milestones) · [Task selection](COMMITS.md#choose-one-task)

## 1.1.0 · Candidate for owner review

[Milestone](https://github.com/mezgou/win-prompt/milestone/2) · [Candidate review](https://github.com/mezgou/win-prompt/issues/33) · [Final engineering audit](https://github.com/mezgou/win-prompt/pull/55) · [Upgrade and rollback](DISTRIBUTION.md#update-move-or-remove)

WinPrompt adds independent Animations, Widget scale and Transparency settings. The widget keeps its position during refreshes, paces transitions to the display and animates quota fills within the same reset window. Keyboard focus, glass controls and the outline have changed. Local history adjusts write batches during import and expiry.

Existing permissions, schema 1, decoder 3 and prices carry over from 1.0.0. Before rolling back, save both effects at System and scale at 100% to restore V1 settings.

The [seven release criteria](ROADMAP.md#stable-release-checklist) await owner review. The owner plans to test [live account ownership and recovery](https://github.com/mezgou/win-prompt/issues/31) and [clean Windows installation and rollback](https://github.com/mezgou/win-prompt/issues/32) manually. Both remain unverified. Native appearance, physical accessibility and display changes still need review. Long idle and hourly traces remain deferred.

## 1.0.0 · Published 29 December 2026

[Portable Windows 11 x64 release](https://github.com/mezgou/win-prompt/releases/tag/v1.0.0) · [Tested tree and accepted limitations](https://github.com/mezgou/win-prompt/pull/26)
