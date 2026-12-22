# Intervention Report - Claude models missing from the picker

- **Date:** 2026-12-22
- **Type:** Corrective
- **Priority:** P3
- **Status:** Fixed, not yet seen on screen

## Symptom

The model picker does not show every model of the connected CLIs. For Claude it offered 4;
Claude Code 2.1.353 offers 14 on the same PC and account.

## Reproduction

`cargo test look_for_real -- --ignored --nocapture` prints what each assistant offers.
Before the fix: Claude 4, Codex 9, Grok 4, OpenCode 23. The last three match what their
own commands print.

## Root cause

`Tool::look_claude` checked the account, then returned four models written in the code.
Codex, Grok and OpenCode were already asked for theirs.

## Fix

`look_claude` sends Claude Code the `initialize` request of its `stream-json` mode, which
answers with its models and their efforts, without any question to a model. The exact
version is kept as the id, so saved settings still match. Versions replaced by a newer one
go last, under "Older", as for OpenCode. A Claude Code that does not answer leaves the four
known models.

### Files changed

- `src/tools.rs` - the lookup, `claude_models`, `is_replaced` shared with OpenCode, two tests
- `docs/ARCHITECTURE.md`, `CHANGELOG.md` - where the list comes from

## Non-regression

- **Regression test:** `tools::tests::claude_lists_all_that_it_offers`
- **Tests run:** full suite, 119 passed, 5 ignored. `look_for_real` after the fix: Claude 14.
  Haiku 4.5, Opus 4.6 and Mythos 5.2 each answered a one-word question from the command line.
- **Not verified:** the list on screen in the rebuilt app; the other newly listed models.

## Risks

- The `initialize` answer is what the Agent SDK uses, but the CLI's help does not describe
  it. If it changes, the four known models come back.
- The Claude lookup takes about 1 s instead of 0.15 s, in the background.

## Follow-ups

- [ ] Claude Code now says which models have the fast mode (`supportsFastMode`). Notchvox
      still offers it for Opus 5.5 only, on purpose: it is billed on top.
