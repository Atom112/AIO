# Providers and Models

## Provider Types

AIO backend matches dedicated Providers in order, falling back to the OpenAI-compatible implementation:

| Type              | Scope                                                              |
| ----------------- | ------------------------------------------------------------------ |
| Google            | Google native generation API and its streaming response format     |
| Anthropic         | Anthropic Messages API                                             |
| Ollama            | Local or LAN Ollama service                                        |
| OpenCode          | OpenCode Go (`opencode.ai`) hosted inference                       |
| Perplexity        | Perplexity (`api.perplexity.ai`)                                   |
| OpenAI-compatible | OpenAI and services compatible with `/chat/completions`, `/models` |

Provider list and model metadata come from the adjacent dependency `@aio/models-data`. Provider configuration only stores toggles, API URLs, enabled models, and other runtime information; model capabilities, context windows, and display names are provided by the catalog.

### OpenCode Go

An OpenCode Go subscription (Go / Go Plus) API key works in AIO as a custom Provider: set the API URL to the OpenAI-compatible endpoint `https://opencode.ai/inference/go/openai/v1` and fetch models via "Fetch models from API". AIO automatically attaches the `x-opencode-session` header to each topic's chat requests (required by the OpenCode Go gateway, which also uses it for routing and prompt-cache optimization). Its Anthropic-protocol endpoints (`/inference/go/anthropic/v1`) follow the "Anthropic-protocol endpoints" rule below; the session requirement on that surface is still being tracked.

### Anthropic-protocol endpoints

Endpoints whose API URL path contains an `anthropic` segment (e.g. the MiniMax family's `https://api.minimax.io/anthropic/v1`) speak the Anthropic Messages protocol: AIO automatically converts the request body, parses the stream, and authenticates with `x-api-key`. Model listing on these endpoints is usually Anthropic-compatible, so no extra configuration is needed.

### Perplexity

Chat requests to `api.perplexity.ai` are automatically mapped to the currently documented `/router/v1/chat/completions` (the legacy Sonar path is gone from the docs). Enter `https://api.perplexity.ai` as the API URL; the model list is served at `/v1/models`.

## Configuration Workflow

1. Enable a Provider in "Settings -> Provider Settings".
2. Confirm the API URL. Custom services should enter the API root path without appending `/chat/completions`.
3. If required by the network, fill in an HTTP/HTTPS proxy URL for the current Provider, e.g. `http://127.0.0.1:7890`.
4. Enter the API Key and verify with "Test Connection".
5. Enable models from the catalog or the service's returned results.

When a request fails, first check the URL, Key, and whether the service supports the selected model. AIO validates HTTP URLs and blocks addresses that do not comply with the current security policy.

Proxy settings are saved per Provider, do not modify the system proxy, and do not affect other Providers, local llama.cpp, MCP, or automatic updates. Sensitive information such as usernames and passwords should not be written directly into the proxy URL.

## Model Catalog and Online Fetching

The settings overview displays the model catalog's Provider, model count, catalog version, and last update time. Manually refreshing downloads a new `models-catalog.json` but does not automatically enable newly added models.

Provider details merge two types of models:

- Catalog models: from `@aio/models-data`, including display name, context window, release date, and capabilities;
- Online models: fetched through the Provider's model API and saved to `fetchedModels`.

For custom Providers without catalog metadata, first use "Fetch models from API"; if the service does not provide a compatible model API, models can be added manually by ID.

Model rows may display the following capability tags:

| Tag       | Meaning                                        |
| --------- | ---------------------------------------------- |
| Vision    | Supports image input                           |
| Tools     | Supports tool calls                            |
| Reasoning | Supports reasoning or native reasoning content |
| Streaming | Supports streaming response                    |
| JSON      | Supports JSON mode                             |

`preview`, `beta`, `experimental`, and `alpha` indicate upstream model status and do not imply that AIO relaxes compatibility or security checks.

## Local llama.cpp

The settings interface currently provides llama.cpp:

- Model format: GGUF;
- Default service address: `http://127.0.0.1:8080/v1`;
- Bring your own engine: AIO detects a local llama.cpp (the settings page links to the official builds when missing — no auto-download);
- Process management: stops the old process before starting a new model, cleans up child processes on application exit.

Model files can be selected by the user (they are not copied to the application data directory; after deleting or moving the original file, the path must be re-selected), or downloaded in one click from the built-in model market (see the next section).

## Local model management

The settings page ships a standalone "Local model management" sub-page (with a llama.cpp / Ollama engine selector) embedding GGUF model search and download, so local models can be fetched without opening a browser:

- **Two-source discovery**: GGUF models from HuggingFace and ModelScope are merged in Auto mode and ranked by download counts (following the sites' own default rankings); search is the primary entry point, querying live. The list switches with the download-source selection (ModelScope / HuggingFace show that platform's models only), each source keeps an independent 6-hour list cache, and the refresh button refreshes both platforms' lists and caches at once.
- **Parameter-size segments**: the list is classified by parameter count (≤1B / 1-3B / 3-7B / 7-14B / 14-32B / 32B+) for hardware-oriented filtering.
- **Hardware recommendation**: the app probes CPU / RAM / GPU (NVIDIA VRAM) at startup, estimates a VRAM or RAM budget at Q4_K_M (~0.62 byte per parameter), shows the recommended parameter size in a top banner, and floats fitting models to the top of the list.
- **Download experience**: single-file and multi-shard GGUFs (`-00001-of-00002`, ...) download fully; pause (checkpoint kept) / resume (HTTP Range) / cancel; free disk space is verified before downloading; per-file, per-source progress.
- **Quant variants**: a repo usually ships several quant tiers (Q4_K_M / Q6_K / Q8_0 ...). The collapsed row shows which tier the one-click download takes and its size; expanding the row offers every tier (a multi-shard family always downloads as a whole). The one-click pick only considers families with complete shards and prefers the tier closest to Q4_K_M (K_M → K_XL → K_L → K_S → K → XS → _0, higher tier on a tie), so it never silently lands on the lowest-bit tier.
- **Download source**: selectable (Auto / ModelScope / HuggingFace); Auto falls back per source in the order ModelScope → hf-mirror.com → huggingface.co (mainland-China networks work via ModelScope by default), and a per-provider proxy is honored too. Gated repos (e.g. Llama) require accepting the license on the website first, then entering a HuggingFace token in the market card (stored in the OS keychain).
- **Auto wiring**: finished models are registered as local models of the selected engine automatically (visible in that provider's "local model files" list, one click to start); llama.cpp uses the first shard as the entry file, Ollama imports via `ollama create` at start.
- **Directory and migration**: the download directory defaults to `<app data dir>/models/local` and can be changed in the market card; on change, downloaded models are migrated (cross-volume falls back to copying) and provider model-path references are rewritten.
- **List caching**: market query results are cached locally for 6 hours (stale-while-revalidate: render the cache first, refresh silently in the background) so reopening the settings page is instant.

## Engine Scanning and Auto-Discovery

The application automatically detects locally installed inference engines on the system at startup and manages their status uniformly.

| Engine    | Identifier  | Status Management                            | API URL                    |
| --------- | ----------- | -------------------------------------------- | -------------------------- |
| llama.cpp | `llama_cpp` | Install detection, start, stop, health check | `http://localhost:8080/v1` |
| vLLM      | `vllm`      | Install detection, start, stop, health check | `http://localhost:8000/v1` |
| Ollama    | `ollama`    | Install detection, start, stop, health check | `http://localhost:11434`   |

### Scanning Mechanism

The `scan_installed_engines` command iterates through registered engine plugins, returning for each:

- `supported` -- whether the current platform is supported;
- `installed` -- whether the engine binary or runtime is installed on the system;
- `version` -- the detected version number (if any);
- `default_port` / `default_api_url` -- the default connection address.

### Engine Status

Each engine has independent status management, including four states:

- **Not installed**: the engine is not detected on the system;
- **Installed**: the engine is available, waiting for the user to start it;
- **Running**: the engine process is running and health check passes;
- **Start failed**: the engine could not start normally (check the logs for the error reason).

### UI Location

The Provider details page displays an engine status indicator. Users can start/stop installed engines from the Provider page. llama.cpp, vLLM, and Ollama share a unified setup experience:

- GGUF file picker (llama.cpp / Ollama);
- Model card display;
- Start/stop buttons and process management;
- Health check (llama.cpp/vLLM use `/health`, Ollama uses `/api/version`).

The Ollama Provider UI is now unified with llama.cpp, eliminating the need for a separate Provider settings page. All three engines are managed through the engine card on the Provider details page.

## Model Selection and Override

- Each chat assistant can bind a preferred model; when unbound, the current global selection is used.
- A project can bind a model and provide working directory context for the Agent.
- Built-in and custom subagents can be configured with independent cloud model overrides.
- When a subagent has no override configured, it inherits the main Agent's model; local models also use inheritance.

See the [Configuration Reference](../reference/configuration.md) for Provider configuration file and key storage locations.
