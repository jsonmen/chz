# chz

**chz** is a minimalist CLI and TUI harness for [chryzantema](https://github.com/jsonmen/chryzantema), built for local and remote agents. Its philosophy is straightforward: keep the client thin, stay out of the inference loop, send events to `chryzantema`, render what comes back, and manage multi-tab/multi-context sessions cleanly.

## Philosophy

- **Thin client, heavy backend:** `chz` does not implement model runners, MCP servers, or tool-execution loops itself—it delegates those to `chryzantema` over its socket client (`chryzantema-hdk`) and ensures `model_manager` and `chat_manager` are available on startup
- **Explicit context & session boundaries:** Loaded model sessions are grouped into tabs (`ModelSession` / `ChzTab`), each with its own context session ID and `chat_mode` flag, switching model/context state explicitly before requests
- **Mode-driven approval ergonomics:** Every tab operates in **ASK**, **BUILD**, or **YOLO** mode so you can trade off caution and friction per task without rewriting model definitions
- **Best-effort local recovery:** Unsaved tab histories are snapshotted to temporary JSON files (`chryzantema_session_<id>.json`) on updates and tab closes, while warning before discarding dirty tabs

## Modes & Approval Behavior

| Mode | `allow_tools` | `ask_tools` | `deny_tools` |
| :--- | :--- | :--- | :--- |
| **ASK** | Restricted to `ask_mode_toolkit` (if set) | Auto-rejected | Blocked by host |
| **BUILD** | Kept from model context | Prompt user (`y`/`n`) | Blocked by host |
| **YOLO** | Merged with `ask_tools` (when both are set) | Auto-approved | Blocked by host |

## CLI Usage

```bash
# One-shot stateless query (prints response to stdout, prompts if approval is required)
chz ask "Summarize this diff" --model <model>

# Open the TUI without a pre-selected prompt
chz ask --model <model>

# Open the stateful TUI chat interface
chz chat --model <model> --chat <chat_id>

```

## TUI Workflows

On startup, `chz` connects to the `chryzantema` socket, checks for `model_manager` and `chat_manager`, and opens a selector for an active session, a saved model, or a context choice (default or custom system prompt).

### Keybindings

* **Selectors (`j`/`k` or `Up`/`Down`, `Enter`, `Esc`):** Navigate lists, confirm a choice, or go back/exit.
* **CommandMode**
* `i` or `Enter`: Enter `ChattingMode` on the active tab.
* `n`: Create a new tab (choosing **Ask**, **Build**, or **Yolo**) or pick a model if none is active.
* `c`: Prompt for a custom system prompt and open a new context tab.
* `s`: Open the saved chat selector and load a chat into the current tab.
* `Tab` / `Right` and `Shift+Tab` / `Left`: Cycle tabs and switch model/context sessions on the server.
* `Up` / `Down`: Scroll chat history.
* `w`: Close the current tab (warns if dirty).
* `q`: Quit (warns if any tab has unsaved messages).


* **ChattingMode**
* `Enter`: Submit prompt.
* `Alt+Enter` or `Shift+Enter`: Insert newline.
* `Ctrl+s`: Save the current tab's history under a title.
* `PageUp` / `PageDown`: Scroll history.
* `Esc`: Return to `CommandMode`.


* **Popups (Approval & Warnings):** `y`/`Enter` to confirm or approve; `n`/`Esc` to reject or cancel.

## Configuration & Files

* **Client config:** Loaded from the platform config directory for `chz` as `chz.toml` (with `CHZ` env prefix support), wrapping `ClientConfig` plus TUI settings (`min_input_height`, `max_input_height`, `status_line`, `ask_mode_toolkit`).
* **Server config:** Read via `chryzantema_config` (`CHRYZANTEMA` prefix) to locate the server socket path.
* **Logs:** `chz.log` files under `<temp_dir>/chz/`.
* **Session snapshots:** `<temp_dir>/chryzantema_session_<id>.json`.

## Installation

The quickest install is the prebuilt binary (~10 MiB):

```bash
curl -fsSL [https://raw.githubusercontent.com/jsonmen/chz/main/install.sh](https://raw.githubusercontent.com/jsonmen/chz/main/install.sh) | sh

```

Custom install directory:

```bash
curl -fsSL [https://raw.githubusercontent.com/jsonmen/chz/main/install.sh](https://raw.githubusercontent.com/jsonmen/chz/main/install.sh) | sh -s -- --dir /usr/local/bin

```

### NixOS / Flakes

Add the flake input and enable the `chz` NixOS module (with optional `settings` written to `chz.toml`):

```nix
{
  inputs.chz.url = "github:jsonmen/chz";

  outputs = { nixpkgs, chz, ... }: {
    nixosConfigurations.your-host = nixpkgs.lib.nixosSystem {
      modules = [
        chz.nixosModules.default
        {
          programs.chz.enable = true;
        }
      ];
    };
  };
}
```

Or run directly without installing:

```bash
nix run github:jsonmen/chz
```

## Build

> **Note:** Linux is currently the only supported platform.

1. **Clone the repository:**

```bash
git clone [https://github.com/jsonmen/chz.git](https://github.com/jsonmen/chz.git)
cd chz
```

2. **Build or install with Nix:**

```bash
nix build
nix profile install
```

## Roadmap

* Add thinking level selection
* Figure out a clean way to format responses
* Add slash/harness commands
* Add skill management
