# Provider marks

The static provider mark assets in this directory are extracted from the MIT-licensed
**T3 Code** source tree (Copyright (c) 2026 T3 Tools Inc., commit
`83a3674ffd84ffb33de768210c806cb1ac53fd80`). They are embedded at compile time by
`crates/shell/src/widgets/views/plugin/brands.rs` to identify providers in Glaze's T3 Code
plugin faces; Glaze never fetches remote icon URLs or arbitrary plugin images.

| File | Provider key | T3 Code source path |
|---|---|---|
| `codex.svg` | `provider-codex` | `apps/web/src/components/Icons.tsx` (`OpenAI`) |
| `claude.svg` | `provider-claude` | `apps/web/src/components/Icons.tsx` (`ClaudeAI`) |
| `antigravity.png` | `provider-antigravity` | `apps/web/src/components/Icons.tsx` (`ANTIGRAVITY_ICON_DATA_URL`) |
| `grok.svg` | `provider-grok` | `packages/provider-grok/src/client.ts` |
| `opencode-light.svg`, `opencode-dark.svg` | `provider-opencode` | `packages/provider-opencode/src/client.ts` |
| `cursor.svg` | `provider-cursor` | `packages/provider-cursor/src/client.ts` |
| `pi.svg` | `provider-pi` | `packages/provider-pi/src/client.ts` |
| `fx.svg` | `provider-fx` | `packages/provider-fx/src/client.ts` |
| `kiro.svg` | `provider-kiro` | `packages/provider-kiro/src/client.ts` / `apps/web/src/components/Icons.tsx` (`KiroIcon`) |
| `muse.svg` | `provider-muse` | `packages/provider-muse/src/client.ts` |

## Trademarks

Provider names and brand marks belong to their respective owners (OpenAI, Anthropic, Google,
xAI, OpenCode, Cursor, Pi, fx, Kiro / AWS, Muse Code / Meta, and T3 Tools Inc.). They are
used solely to identify those providers in user-configured T3 Code status widgets; Glaze is
not affiliated with or endorsed by any of them.

## Licence

The extracted files are redistributed under the MIT License from T3 Code (reproduced in full
in the repository's [THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)).
