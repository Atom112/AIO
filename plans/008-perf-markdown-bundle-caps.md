# Plan 008: Kill the streaming-markdown quadratic and code-split the heavy chat-route deps

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src/shared/components/Markdown.tsx src/features/chat/ChatPage.tsx src/features/chat/components/ShareModal.tsx src-tauri/src/commands/cloud/payloads.rs src-tauri/src/commands/cloud/client.rs src-tauri/src/services/memory/code.rs`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P2
- **Effort**: M (four fixes; the markdown one is the involved one)
- **Risk**: MED (markdown rendering path is the most user-visible surface
  in the app)
- **Depends on**: none
- **Category**: perf
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

Four performance defects, three of them on the chat hot path:

1. **Streaming markdown re-parse is quadratic in reply length.**
   `renderMarkdownHtml` keys its cache on the ENTIRE raw content string
   and runs `marked.parse` + highlight.js + `DOMPurify.sanitize` on cache
   miss. During streaming, every 80ms flush produces a new cache key (the
   message grows monotonically across all rounds of a turn), so the whole
   message is re-tokenized/re-highlighted/re-sanitized every flush — and
   the 64-entry wholesale cache clear evicts completed messages too. On
   code-heavy replies hljs dominates; jank grows toward the end of long
   answers.
2. **jspdf + html-to-image load eagerly with the chat route** (static
   import of `ShareModal` in `ChatPage.tsx:128` → static jspdf/toCanvas
   imports in `ShareModal.tsx:16,21`) — hundreds of KB for a rarely-used
   modal.
3. **Cloud payload downloads are unbounded** (`response.bytes()` +
   gzip `read_to_end` with no cap) — a compromised cloud server can
   exhaust memory (every comparable surface in the codebase caps input).
4. **Code-RAG brute-force fallback materializes the whole vector table per
   query** — ~15MB + full decode CPU per query at 10k chunks, inside the
   store lock; the facts path was already fixed to stream (the comment in
   `store/search.rs:14-24` documents the identical historic waste).

## Current state

- `src/shared/components/Markdown.tsx` (~605 lines) — marked + DOMPurify
  renderer used by every chat/harness/subagent surface.

```typescript
// src/shared/components/Markdown.tsx:424-428 — cache keyed on ENTIRE content
const renderMarkdownHtml = (raw: string): string => {
  if (!raw.trim()) return '';
  const cached = renderCache.get(raw);
  if (cached !== undefined) return cached;
  const parsed = marked.parse(raw) as string;
```

```typescript
// src/shared/components/Markdown.tsx:482-484 — wholesale clear at 64
if (renderCache.size >= RENDER_CACHE_MAX) {
  renderCache.clear();
}
```

```typescript
// src/shared/components/Markdown.tsx:593 — re-evaluates on every content change
<div class="markdown-segment" innerHTML={renderMarkdownHtml(seg().content)} />
```

The component already splits content into segments
(`parseSegments`, ~lines 367-417: think blocks vs markdown, order
preserved, trailing unclosed think block during streaming). Segments are
rendered via `<Index each={segments()}>` — per-segment memoization is
ALREADY the render shape; the cache just needs to key per segment.
Also relevant: `isStreamingSegment` (line 370) already knows which
segment is mid-stream.

Flush cadence: `src/features/chat/hooks/chatEventListeners.ts:80`
(`FLUSH_MS = 80`), batched per stream.

- `src/features/chat/ChatPage.tsx:128` — `import ShareModal from
'./components/ShareModal';` (static).
- `src/features/chat/components/ShareModal.tsx:16,21` —
  `import { toCanvas, toPng } from 'html-to-image';` /
  `import { jsPDF } from 'jspdf';` (static).
- `src/shared/components/Markdown.tsx:6` — `import hljs from
'highlight.js';` (full distribution, ~190 grammars).
- Mermaid precedent: the file already lazy-loads mermaid via dynamic
  import (~lines 220-242) — the pattern to follow.

- `src-tauri/src/commands/cloud/payloads.rs:196-231` — `fetch_one`:

```rust
// payloads.rs (fetch_one) — no size cap anywhere:
let response = client.get(url).bearer_auth(token).send().await?;
// ... response.bytes().await  (unbounded)
```

And `maybe_gunzip` (~90-102) does `read_to_end` unbounded.
`src-tauri/src/commands/cloud/client.rs:519-527` (`get_presigned`)
likewise. Comparable caps elsewhere: SSE line buffers 64-256 KiB,
registry documents 4 MiB (grep `MAX_` in `commands/apps/registry.rs`
and `plugins/harness/acp.rs` for the in-repo precedent).

- `src-tauri/src/services/memory/code.rs:337-350` — `search_code_db`
  fallback collects `Vec<(String, Vec<f32>)>` of ALL `code_chunks`
  embeddings then `brute_force_topk`. The fixed facts path:
  `src-tauri/src/services/memory/store/search.rs:14-45` — streaming
  row-loop (decode + cosine per row, keep top-k), with a comment
  documenting exactly this historic waste.

Repo conventions that apply:

- Tailwind only, CSS variables for colors, no inline styles beyond the
  documented modal/acrylic pattern.
- No new user-facing strings expected (perf-only changes).
- Rust: `ierr!` for user-facing errors; consts in SCREAMING_SNAKE with a
  doc comment.
- The RAG checklist (extensions.md:92-101) applies to the code.rs change:
  run the eval guard.

## Commands you will need

| Purpose              | Command                                                                                           | Expected on success         |
| -------------------- | ------------------------------------------------------------------------------------------------- | --------------------------- |
| Typecheck            | `npm run typecheck`                                                                               | exit 0                      |
| Lint                 | `npm run lint`                                                                                    | exit 0                      |
| Unit tests           | `npm run test:unit`                                                                               | all pass                    |
| Build (bundle sizes) | `npm run build`                                                                                   | exit 0 — record chunk sizes |
| Rust tests           | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml`                                         | all pass                    |
| Clippy               | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`                        | exit 0                      |
| RAG eval guard       | `cargo +1.97.1 test --lib --manifest-path src-tauri/Cargo.toml eval_rag -- --ignored --nocapture` | guard assertion passes      |

## Scope

**In scope**:

- `src/shared/components/Markdown.tsx`
- `src/features/chat/ChatPage.tsx` (one import line)
- `src/features/chat/components/ShareModal.tsx` (import shape only, if
  the lazy-load moves the imports)
- `src-tauri/src/commands/cloud/payloads.rs`
- `src-tauri/src/commands/cloud/client.rs`
- `src-tauri/src/services/memory/code.rs`

**Out of scope**:

- The think-block splitter (`parseSegments`) — its behavior stays exactly
  as is.
- The DOMPurify sanitizer config (F1/F2/F3 security hardening) — do not
  touch.
- `renderMermaidBlock` machinery.
- The per-tool-result persistence batching (separate finding).
- Any change to the 80ms flush cadence in chatEventListeners.ts.

## Git workflow

- Branch: `dev-perf-markdown-streaming` from `dev`.
- One commit per fix. Conventional Commits. Example:
  `perf(chat): segment-cache markdown rendering during streaming`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Segment-level cache + cheap streaming tail

In `src/shared/components/Markdown.tsx`:

1. Keep `renderCache` but key it per SEGMENT (it is already called as
   `renderMarkdownHtml(seg().content)` — the input IS the segment; the
   defect is only that a growing markdown segment still changes key every
   flush). The fix is about the STREAMING segment, not the keying:
2. In the component's render (line ~593), render the still-growing
   markdown segment as PLAIN TEXT (escaped, like the think-block streaming
   path renders) while the message is streaming, and do the full
   marked+hljs+DOMPurify pass only on non-growing segments. The component
   already receives/receives streaming context via
   `isStreamingSegment` (line 370, currently think-only) — extend the
   notion to the trailing markdown segment while `props` indicate
   streaming (check what prop carries "isStreaming" into Markdown — grep
   its usages; if the prop doesn't exist yet, thread it from the one
   caller that renders the live message — find `isStreaming`/
   `isThinking` usage in MessageBubble.tsx / ChatInterface.tsx and pass it
   down; that threading may touch ONE more file — allowed, name it in the
   commit).
3. When the stream ends (prop flips), the final full render happens once —
   total parse work becomes O(final_length) + O(1) instead of
   O(final_length × flushes).
4. Improve the cache eviction while here: replace the wholesale `clear()`
   with a proper LRU (Map insertion-order trick: on hit, delete+re-set; on
   overflow, delete the FIRST key) — 5 lines, no new dependency.

   Behavior notes to preserve exactly:
   - Think blocks keep their existing streaming rendering (ThinkBlock
     already handles isStreaming).
   - Completed messages render identically to today (full markdown).
   - Code-block headers/copy buttons (renderer.code) unchanged.

**Verify**: `npm run typecheck && npm run lint && npm run test:unit` →
pass. Manual smoke (if a dev environment is available): stream a long
reply, confirm the live tail renders as text and flips to rendered
markdown at done. If no runtime is available, state that in the report.

### Step 2: Lazy-load the share modal's heavy libs

In `src/features/chat/ChatPage.tsx:128`, replace the static import with
SolidJS lazy:

```tsx
const ShareModal = lazy(() => import('./components/ShareModal'));
```

wrapping its render site in `<Suspense>` if it is not already (grep the
render site; Solid `lazy` requires a Suspense boundary — Layout already
has one at the route level, but a local one avoids full-page fallback).
Alternatively (acceptable): keep ShareModal static and move ONLY the two
heavy imports inside its export handlers (`const { jsPDF } = await
import('jspdf')` at first use). Choose the variant with the smaller diff
that keeps the modal's open→first-export latency reasonable; lazy-loading
the whole modal also defers `marked`-for-export and DOMPurify (already
loaded) — either is fine.

**Verify**: `npm run build` → exit 0; compare
`dist/assets/ChatPage-*.js` size before/after (record both numbers in the
report; expect a drop roughly the size of jspdf+html-to-image).

### Step 3: Cap cloud payload downloads

In `src-tauri/src/commands/cloud/payloads.rs`:

1. Add a module const (with doc comment citing the in-repo cap precedents):

```rust
/// Max downloaded payload/attachment size (decompressed). Mirrors the input
/// caps on every other network surface (SSE line buffers, registry docs);
/// the cloud server is self-hosted but not memory-exhaustion-trusted.
pub(crate) const MAX_PAYLOAD_BYTES: u64 = 64 * 1024 * 1024;
```

(Pick the value by reading what attachments can legitimately be — the
attachment upload cap on the same file/module is the right reference;
if uploads cap at N MB, downloads cap at the same N. Find it.) 2. In `fetch_one`: check `content_length()` when present (reject over
cap), and read the body bounded:
`response.take(MAX_PAYLOAD_BYTES).bytes()` semantics — with reqwest,
use `response.chunk()` accumulation with a running limit, or
`let mut limited = response.take(cap); limited.bytes().await`. 3. In `maybe_gunzip`: bound the decompressed size — read via
`take(cap)` on the decoder stream then `read_to_end` (the extra
bytes-truncated error becomes a user-facing `ierr!`). 4. Apply the same cap in `client.rs:get_presigned` (~519-527). 5. Tests: payloads.rs and client.rs likely have no test module (the
collab.rs stub-server harness exists —
`src-tauri/src/commands/cloud/collab.rs:795-810` `spawn_stub`). Add a
stub-served oversized-body test asserting the error, IF wiring the stub
into payloads.rs is <30 lines; otherwise add the cap logic with unit
tests on the gunzip bound only (feed a small gzip that inflates past a
tiny test cap). Prefer the second, simpler option.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml cloud`
→ pass.

### Step 4: Stream the code-RAG fallback

In `src-tauri/src/services/memory/code.rs:337-350`, replace the
collect-all-then-topk with the streaming pattern from
`store/search.rs:14-45` (read that function first — it decodes + scores
per row and keeps a running top-k). Keep `brute_force_topk` exported (its
other callers/tests stay).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml memory`
→ pass; then the eval guard:
`cargo +1.97.1 test --lib --manifest-path src-tauri/Cargo.toml eval_rag -- --ignored --nocapture`
→ guard assertion passes (results identical — same math, streaming shape).

### Step 5: Full gate

**Verify**: `npm run verify` → all pass (frontend + Rust).

## Test plan

- Step 1: no unit tests (rendering behavior; repo has no component-test
  infra). Gates: typecheck/lint/test:unit + manual smoke if possible.
- Step 3: gunzip-bound unit test (tiny cap, small bomb) + optional
  stub-server oversize test.
- Step 4: existing memory tests + eval guard (numbers must be identical).
- Record before/after bundle sizes for Step 2 in the report.

## Done criteria

ALL must hold:

- [ ] `grep -n "renderCache.clear()" src/shared/components/Markdown.tsx` returns no match (LRU eviction in place)
- [ ] The streaming markdown segment renders via the plain-text path while streaming (grep for the new condition; named in your report)
- [ ] `grep -n "import ShareModal" src/features/chat/ChatPage.tsx` shows a lazy import (or ShareModal.tsx shows dynamic imports of jspdf/html-to-image)
- [ ] `grep -n "MAX_PAYLOAD_BYTES\|MAX_ATTACHMENT" src-tauri/src/commands/cloud/payloads.rs src-tauri/src/commands/cloud/client.rs` returns matches
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` exits 0; eval guard passes
- [ ] `npm run verify` exits 0
- [ ] `git status` shows only in-scope files (plus one named caller file if streaming-prop threading required it)
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- The Markdown component's callers do not carry a usable streaming signal
  and threading one touches more than ONE extra file.
- Rendering the streaming tail as plain text breaks the think-block
  splitter's expectations (parseSegments assumes markdown segments render
  via innerHTML) in a way that needs more than the `Show`/fallback shape
  already present.
- The legitimate attachment size is larger than any sane cap (i.e. the
  upload path is effectively uncapped too — then the cap value needs a
  product decision, report the numbers).
- The eval guard regresses after Step 4 (would mean the streaming rewrite
  changed semantics — do not "fix" the eval).
- hljs core-only registration (if you attempt it) cannot reproduce the
  current highlight behavior for the languages the icon table covers —
  then SKIP the hljs part entirely (it was optional) and note it.

## Maintenance notes

- Step 1 deliberately reuses the existing think-block streaming notion —
  the invariant is "exactly one full-parse per segment per message", and
  any new segment type added to `parseSegments` must decide
  streaming-vs-final rendering.
- The LRU is size-bounded at 64 entries (unchanged) — if messages grow
  (longer agent turns), revisit the bound, not the eviction strategy.
- Cap values: keep upload and download caps adjacent in the module so
  future changes move them together.
- Reviewer focus: no sanitizer-config changes, no flush-cadence changes,
  identical eval numbers.
