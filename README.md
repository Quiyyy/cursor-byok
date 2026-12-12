<div align="center">

<img src="./apps/desktop/src-tauri/icons/icon.svg" width="76" alt="Cursor BYOK" />

# Cursor BYOK

A local model gateway and desktop manager for Cursor.

[中文](./README-CN.md) · [Download](https://github.com/Quiyyy/cursor-byok/releases) · [Development](./MAINTAINING.md) · [Issues](https://github.com/Quiyyy/cursor-byok/issues)

[![CI](https://github.com/Quiyyy/cursor-byok/actions/workflows/ci.yml/badge.svg)](https://github.com/Quiyyy/cursor-byok/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

</div>

Cursor BYOK connects Cursor to the model APIs and accounts you configure. The desktop app manages models, account connections, request history, and usage through a local Rust service.

Development, documentation, issues, and releases are maintained in **[Quiyyy/cursor-byok](https://github.com/Quiyyy/cursor-byok)**.

![Usage overview with demonstration data](./images/overview-en.png)

## Features

- **Model connections:** OpenAI Responses, OpenAI Chat Completions, and Anthropic Messages compatible endpoints; custom headers, reasoning settings, and request parameters.
- **Account connections:** built-in Codex, Grok, and Google integrations, model synchronization, account status, and credential renewal where supported.
- **Model management:** add, edit, duplicate into a draft, group, reorder, and test models. Model configuration and tests do not require enabling Cursor takeover.
- Use the **Cursor** switch at the bottom of the sidebar to enable takeover. The default integration requires a local certificate. Switching it off restores the native entry files and removes the managed proxy settings.
- If a Cursor update breaks integration, open **Adapter** and copy the instructions so your coding agent can fix the adapter, apply it and check the result. You can also edit the source yourself. Validation and activation run local driver code, so use only trusted sources. [Usage guide](./docs/GETTING_STARTED.md#适配)
- **Usage and diagnostics:** call history, token usage, cache statistics, estimated cost, and daily activity.
- **Desktop app:** Windows, macOS, and Linux; Chinese, English, and Portuguese; light and dark themes.

Model requests go to the providers you choose. Model API charges and account permissions are determined by those providers. Cursor BYOK is an independent project and is not affiliated with Cursor.

## Quick start

1. Download the appropriate package from [Releases](https://github.com/Quiyyy/cursor-byok/releases).
2. Open **Model → Add** to configure an API endpoint, key, and model ID, or open **Plugins** to connect an account and select models in its catalog.
3. Save and test the model. For account-based models, save the catalog selection so they appear on the **Model** page.
4. Turn on **Cursor** above **Settings** in the sidebar. If certificate preparation is required, follow the application’s instructions, refresh its status, then enable takeover.
5. Keep Cursor BYOK running. Fully restart Cursor after the initial setup, open a new conversation, and select the configured model. Cursor’s **Auto** option does not select your BYOK models.

Updates are distributed through this repository’s releases. If an existing installation uses another update channel, install a package from this repository once before relying on in-app updates.

The screenshots use demo data from the current source tree. On Windows and Linux, the title bar pairs an outline arch with the Cursor BYOK name. A gray highlight marks the current page. The Cursor switch turns blue when takeover is on.

## Models and accounts

![Model list](./images/models-en.png)

Model names can be edited directly. Common operations remain in the row; grouping and ordering options are available in the page’s **⋯** menu. Advanced model parameters are collapsed by default.

![Account connections on the Plugins page](./images/accounts-en.png)

Account management and the model catalog share one dialog. Catalog selections take effect when saved. If authorization expires, choose **Reauthorize** on the existing account and sign in to the same account to keep its model configuration.

## How requests flow

```text
Cursor Agent Host → native LocalAgentClient
                         ├─ native prompts, tools, state and execution loop
                         └─ BYOK model gateway → configured API / account plugin
                                                    │
Cursor native UI ← native Agent events ← model stream┘
```

Settings, account data, and request records are stored locally. TAB completion connects directly to Cursor’s official service by default, with an optional custom service address. It is separate from the chat models.

The current source reuses Cursor's complete installed local Agent runtime. Cursor owns model-family prompts, tool definitions, execution, checkpoints, permissions, and MCP. BYOK handles model routing, provider protocols, accounts, and usage recording. The native model picker factory also supplies model parameters and defaults. See [native integration maintenance](./server/native-agent/README.md) for installation, recovery, and verification boundaries. This source architecture may differ from previously published releases.

## Documentation

| Document | Purpose |
| --- | --- |
| [Getting started](./docs/GETTING_STARTED.md) | Setup, model configuration, takeover, and troubleshooting (Chinese) |
| [Maintenance](./MAINTAINING.md) | Development, checks, isolated UI debugging, and releases |
| [Architecture](./docs/ARCHITECTURE.md) | Directories, runtime ownership, and data flow |
| [Maintenance status](./docs/MAINTENANCE_STATUS.md) | Verified fixes and remaining validation work |
| [Assets](./docs/ASSETS.md) | Icons, screenshots, fonts, and asset update rules |
| [Third-party notices](./docs/THIRD_PARTY.md) | Dependency provenance and license boundaries |

## Contributing

Use this repository’s [Issues](https://github.com/Quiyyy/cursor-byok/issues) and [Pull Requests](https://github.com/Quiyyy/cursor-byok/pulls). Include the application version, operating system, and a minimal reproduction. Remove API keys, account credentials, and private source code from reports.

Read [AGENTS.md](./AGENTS.md) and [MAINTAINING.md](./MAINTAINING.md) before changing code. Merging a pull request does not publish a release.

## License

[MIT](./LICENSE). Existing copyright notices and Git authorship remain intact.
