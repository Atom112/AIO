# Plan 004: Batch memory-store writes (reindex N+1, import transaction) and make the RAG fusion test exercise shipped code

> **Executor instructions**: Follow this plan step by step. Run every
> verification command and confirm the expected result before moving to the
> next step. If anything in the "STOP conditions" section occurs, stop and
> report — do not improvise. When done, update the status row for this plan
> in `plans/README.md`.
>
> **Drift check (run first)**:
> `git diff --stat 6e99d9e..HEAD -- src-tauri/src/services/memory`
> If any in-scope file changed since this plan was written, compare the
> "Current state" excerpts against the live code before proceeding; on a
> mismatch, treat it as a STOP condition.

## Status

- **Priority**: P1
- **Effort**: M (three S-sized fixes in one subsystem)
- **Risk**: LOW
- **Depends on**: none
- **Category**: perf / tests
- **Planned at**: commit `6e99d9e`, 2026-12-03

## Why this matters

The project-memory (RAG) store has three defects in the same subsystem:

1. **Reindex is an N+1 with per-fact autocommit** — it SELECTs both `id` and
   `content`, throws the content away, re-reads each fact individually, and
   commits each embedding write separately (~6000 autocommit statements on a
   2000-fact backfill). Reindex is the path users sit and wait on with a
   progress bar.
2. **`import_facts` opens one transaction per fact** — a 500-fact import
   costs ~500 WAL commits; the codebase already fixed this exact bug class
   for code chunks (see the M-4 comment in
   `src-tauri/src/services/memory/code.rs:189-193`).
3. **The RRF fusion test asserts on its own copy of the formula** — it never
   calls production code, so the ranking semantics of the whole RAG feature
   can regress to any formula while the suite stays green. Same disease one
   function up: `graph_boost` is `#[cfg(test)]`-only and the production
   `apply_graph_boost` re-inlines the formula.

Fix 3 matters as much as 1-2: it is the only thing that will catch a future
ranking regression.

## Current state

Files and roles (all under `src-tauri/src/services/memory/`):

- `store/mod.rs` (~1816 lines) — `MemoryStore`: per-project SQLite CRUD,
  FTS5, vector upserts, reindex, import/export.

**Defect 1 — reindex N+1** (`store/mod.rs:~980-1010`):

```rust
// store/mod.rs:984-996 — SELECT both columns, keep only the id
let ids: Vec<String> = {
    let conn = self.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, content FROM facts WHERE status = ?1 AND embedding IS NULL")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![STATUS_ACTIVE], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect_rows("store")
};
let total = ids.len();
for id in ids {
    let content = self.get_fact(&id).map(|f| f.content).unwrap_or_default();  // ← re-read
    on_progress(embedded, total);
    match embed_one(content).await {
        Ok(Some((model, dim, v))) => {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            self.write_embedding(&conn, &id, &(model, dim, v))   // ← autocommit per fact
                .map_err(|e| e.to_string())?;
            drop(conn);
            embedded += 1;
        }
        // ...
    }
}
```

**Defect 2 — import per-fact transaction** (`store/mod.rs:663-720`):
`import_facts` loops `self.upsert_fact(&fact, None)`; each `upsert_fact`
opens its own transaction (`store/mod.rs:345`) and does a `get_fact`
read-back (`store/mod.rs:471-472`).

**Defect 3 — RRF test tautology** (`retrieve.rs:329-384`):

```rust
// retrieve.rs:357-372 — the test re-implements the fusion inline
let mut rrf: HashMap<String, f32> = HashMap::new();
for list in lists {
    for (i, hit) in list.iter().enumerate() {
        *rrf.entry(hit.id.clone()).or_insert(0.0) += 1.0 / (60.0 + i as f32 + 1.0);
        // ...
    }
}
// asserts on `out` built from THIS copy — production `merged_search` /
// `iterative_search` (retrieve.rs:178-194, 249-262) inline their own copies
```

And the twin (`retrieve.rs:264-303`):

```rust
// retrieve.rs:264 — cfg(test)-only function; production re-inlines the formula
#[cfg(test)]
pub fn graph_boost(fact_entities: &[String], query: &str, base: f32) -> f32 {
    // ...
    base * (1.0 + 0.15 * hits.min(2) as f32)
}
// retrieve.rs:287 — production re-inlines: h.score *= 1.0 + 0.15 * (*n).min(2) as f32;
```

Note there are ~4 near-copies of the `1/(60+rank+1)` loop:
`retrieve.rs:187`, `retrieve.rs:239`, `code.rs:388`,
`store/search.rs:135,219`.

Repo conventions that apply:

- Error handling: `.map_err(|e| e.to_string())?`; user-facing errors via
  `crate::ierr!` (bilingual).
- Batching precedent: `fetch_scored_batch` in
  `src-tauri/src/services/memory/store/search.rs:243-299` (one IN-clause
  per 100 candidates) and the transaction comment in
  `src-tauri/src/services/memory/code.rs:189-193` ("M-4 ... ~20-30k
  independent fsyncs").
- Tests are inline `#[cfg(test)]` modules.
- **RAG change checklist** (`docs/en/development/extensions.md:92-101`): for
  retrieval changes, run the eval benchmark and paste results; do NOT
  delete historical regression cases. This plan's fusion extraction is
  behavior-preserving — the guard assertion must still pass.

## Commands you will need

| Purpose            | Command                                                                                           | Expected on success                        |
| ------------------ | ------------------------------------------------------------------------------------------------- | ------------------------------------------ |
| Memory-store tests | `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml memory`                                  | all pass                                   |
| RAG eval (guard)   | `cargo +1.97.1 test --lib --manifest-path src-tauri/Cargo.toml eval_rag -- --ignored --nocapture` | runs; hybrid NDCG within historical bounds |
| Clippy             | `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`                        | exit 0                                     |
| Format             | `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml`                                  | no diff                                    |

## Scope

**In scope**:

- `src-tauri/src/services/memory/store/mod.rs` (reindex loop, import_facts)
- `src-tauri/src/services/memory/retrieve.rs` (fuse_rrf extraction,
  graph_boost wiring, tests)
- `src-tauri/src/services/memory/code.rs` (switch its fusion loop to the
  shared function — read-only understanding first, it is a small edit)
- `src-tauri/src/services/memory/store/search.rs` (its two RRF copies join
  the shared function — small edits at lines ~135 and ~219)

**Out of scope**:

- `vec0.rs`, `vector.rs` — the vec0/brute-force mechanics stay.
- The embedding plugins (`plugins/embed/`).
- Any scoring-semantics change: the constant 60, the 0.15 graph boost, the
  1.1 recency boost all stay EXACTLY as they are. This plan only
  consolidates copies and batches writes.

## Git workflow

- Branch: `dev-perf-memory-batching` from `dev`.
- Commits: one per defect (reindex, import, fuse_rrf). Conventional
  Commits. Example: `perf(memory): batch reindex embedding writes`
- Do NOT push or open a PR unless instructed.

## Steps

### Step 1: Fix the reindex N+1

In `store/mod.rs` (~980-1010), carry the content through instead of
re-reading:

```rust
let pairs: Vec<(String, String)> = {
    let conn = self.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, content FROM facts WHERE status = ?1 AND embedding IS NULL")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![STATUS_ACTIVE], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    rows.collect_rows("store")
};
let total = pairs.len();
for (id, content) in pairs {
    on_progress(embedded, total);
    // embed_one(content).await ... (unchanged)
}
```

Read `collect_rows` first (defined in `services/memory/mod.rs`) to get the
row-mapper shape right.

Keep the per-fact lock acquisition for the write if simplifying it risks
holding the store mutex across the embedding network/ONNX call — the
embedding MUST happen outside the lock (it already does). The transaction
wrapping (Step 1b): wrap each BATCH of `write_embedding` calls in one
transaction if the write loop can hold the same locked connection for a
reasonable batch (e.g. 100). Look at how `write_embedding` is defined
(what statements it runs) and at the `import_facts` fix below; prefer the
same helper. If the progress callback ordering makes batching awkward,
wrap in chunks of 100 and call `on_progress` per chunk boundary — read the
reindex caller (`commands/embedding.rs` or wherever `on_progress` comes
from; grep `reindex` in `src-tauri/src/commands/`) to see if per-fact
progress granularity is load-bearing for the UI progress bar. If it IS
per-fact, keep `on_progress(embedded, total)` per fact but still batch the
DB writes.

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml memory`
→ pass (existing reindex tests, if any — grep `reindex` in the test module).

### Step 2: One transaction for `import_facts`

In `store/mod.rs:663-720`, replace the loop of `upsert_fact` calls with a
batched path. Two acceptable shapes:

(a) Preferred: extract the transactional body of `upsert_fact` (the part
between BEGIN/COMMIT) into a private `upsert_fact_in_tx(conn, fact, ...)`
taking `&Connection`, then:

```rust
pub fn import_facts(&mut self, /* ... */) -> Result<ImportStats, String> {
    let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
    for fact in facts {
        if let Err(e) = self.upsert_fact_in_tx(&conn, fact, /* ... */) {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
    // counts
}
```

(b) If `upsert_fact`'s transactional body is not cleanly extractable, add a
dedicated batch INSERT path that skips the per-fact read-back (the
materialized `MemoryFact` return value is unused by the import loop —
verify by reading the loop).

Match the `BEGIN IMMEDIATE` pattern used in
`src-tauri/src/commands/config.rs:271-278` ("batched writes ... avoids
per-row autocommit fsync").

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml memory`
→ pass (existing import/export round-trip tests must stay green — they
cover correctness of the batched path).

### Step 3: Extract `fuse_rrf` and make production use it

1. In `retrieve.rs`, add a pure function near the top (after imports):

```rust
/// Reciprocal-rank fusion over multiple ranked lists. Shared by merged_search,
/// iterative_search, code search fusion, and the regression tests — single
/// implementation so the tested formula IS the shipped one.
pub(crate) fn fuse_rrf(lists: Vec<Vec<ScoredFact>>, k: usize, rrf_k: f32) -> Vec<ScoredFact> {
    // 1/(rrf_k + rank + 1) accumulation; first occurrence carries the fact;
    // sort desc by fused score; truncate k.
}
```

The constant today is 60.0 — keep it as a parameter with the existing
literal passed at call sites, or hardcode 60.0 inside and omit the
parameter (check all four call sites first; a parameter only if they
actually differ — read `retrieve.rs:187`, `retrieve.rs:239`,
`code.rs:388`, `store/search.rs:135,219` and check each one's `k` and
constant).

2. Replace the four inline copies with calls to `fuse_rrf` (behavior
   must be identical: same accumulation, same first-occurrence-wins, same
   sort, same truncation).

3. Rewrite `test_rrf_merge` (retrieve.rs:329-384) to call `fuse_rrf` and
   keep the SAME assertions (b beats a, score ordering). Delete the inline
   copy.

4. `graph_boost`: remove the `#[cfg(test)]` attribute and the "this
   function exists for unit-test regression" comment; make production
   `apply_graph_boost` (retrieve.rs:287-303) call `graph_boost` per fact
   (passing the fact's entity-hit count) instead of re-inlining
   `h.score *= 1.0 + 0.15 * (*n).min(2) as f32`. Verify the two formulas
   are truly identical first — the test version filters entities by
   `len() >= 2` and bidirectional `contains`; the production version
   receives a precomputed hit-count map from `relation_entity_hits`. If
   they differ in more than shape, STOP and report (the plan is
   consolidation, not re-derivation).

**Verify**: `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml memory`
→ pass, including the rewritten `test_rrf_merge`.

### Step 4: RAG guard eval

Per the repo's own checklist (extensions.md:92-101), run the eval and
confirm no regression (the fusion extraction is behavior-preserving, so
hybrid NDCG must be unchanged):

**Verify**: `cargo +1.97.1 test --lib --manifest-path src-tauri/Cargo.toml eval_rag -- --ignored --nocapture`
→ runs to completion; note the vector-only / FTS / hybrid NDCG@10, MRR, P@5
in the PR description. The guard assertion (<0.15 NDCG drop) must hold.

### Step 5: Full gate

**Verify**:

- `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` → exit 0
- `cargo +1.97.1 fmt --check --manifest-path src-tauri/Cargo.toml` → no diff
- `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml` → all pass

## Test plan

- Existing import/export round-trip tests validate Step 2 (do not weaken
  them).
- Rewritten `test_rrf_merge` calls production `fuse_rrf` (Step 3).
- New micro-test (optional but cheap): assert `fuse_rrf` truncates at `k`
  and that a fact appearing in two lists outranks a single-list fact at
  equal base score — these already exist as the current assertions; keep
  them.
- The eval run is the semantic guard.

## Done criteria

ALL must hold:

- [ ] `grep -n "get_fact(&id)" src-tauri/src/services/memory/store/mod.rs` returns no match inside the reindex function
- [ ] `grep -n "fn fuse_rrf" src-tauri/src/services/memory/retrieve.rs` returns a match WITHOUT `#[cfg(test)]` above it
- [ ] `grep -c "1.0 / (60.0" src-tauri/src/services/memory/retrieve.rs src-tauri/src/services/memory/code.rs src-tauri/src/services/memory/store/search.rs` shows exactly ONE occurrence (inside `fuse_rrf`) across all three files
- [ ] `grep -n "cfg(test)" src-tauri/src/services/memory/retrieve.rs` has no match directly above `fn graph_boost`
- [ ] `cargo +1.97.1 test --manifest-path src-tauri/Cargo.toml memory` exits 0
- [ ] eval_rag guard assertion passes
- [ ] `cargo +1.97.1 clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` exits 0
- [ ] `git status` shows only in-scope files
- [ ] `plans/README.md` status row updated

## STOP conditions

Stop and report back if:

- The four RRF call sites use DIFFERENT constants or k semantics (then the
  extraction needs a design decision, not mechanical wiring).
- `graph_boost` and `apply_graph_boost` differ semantically beyond shape.
- The reindex progress callback is load-bearing per-fact AND batching
  while keeping per-fact progress is impossible without restructuring
  beyond this plan's shape.
- `import_facts`'s loop actually uses the upsert return values (the plan
  assumed it does not — verify).
- Any eval_rag number regresses beyond the guard threshold after the
  fusion extraction (would mean the copies had already drifted — report
  the divergence instead of "fixing" it silently).

## Maintenance notes

- After this plan, `fuse_rrf` is the single ranking-fusion implementation —
  any future scoring change (e.g. SPLADE per the P3-2 conclusion in
  extensions.md:102-105) must go through it and the eval.
- The transaction helpers created here are the pattern for any future bulk
  path in the memory store (consolidation, pruning).
- Reviewer focus: identical eval numbers before/after (paste both in the
  PR), and that no historical regression case was deleted (checklist rule).
