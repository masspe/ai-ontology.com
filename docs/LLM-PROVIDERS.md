# Language-model providers


`ontology-rag` ships these `LanguageModel` implementations:

| Backend             | Constructor                             | Default model     |
| ------------------- | --------------------------------------- | ----------------- |
| Echo (offline fake) | `EchoModel`                             | `echo`            |
| Anthropic Messages  | `AnthropicModel::new(key)`              | `claude-opus-4-7` |
| OpenAI Chat         | `OpenAiModel::new(key)`                 | `gpt-4o-mini`     |
| DeepSeek Chat       | `OpenAiModel::deepseek(key)`            | `deepseek-chat`   |
| Infomaniak AI Tools | `OpenAiModel::infomaniak(key, product)` | *(none — pick one)* |

DeepSeek and Infomaniak are OpenAI-compatible byte-for-byte (streaming SSE
and the `usage` block included), so they share `OpenAiModel` with a different
base URL. Every HTTP client supports streaming, retries 408 / 409 / 429 / 5xx
with full-jitter exponential backoff (3 retries by default), and honors
server-sent `retry-after`.

`v1_api_url(base, path)` builds every endpoint and inserts the `/v1` segment
only when the base URL does not already carry one, so both documented
spellings of a base URL work.

## Configuring an LLM provider

**Credentials live in the settings file, never in the environment.** There is
no `*_API_KEY` variable and no provider flag on `ontology serve`.

* The file is `<data>/settings.json`, or `./.ontology/settings.json` when no
  `--data` directory is given. Override with `--settings <path>`.
* It is created on the first save and holds the keys, so it survives
  restarts — sealed (AES-256-GCM) with the master key in `master.key`
  beside it, generated on first use, or in `ONTOLOGY_MASTER_KEY` (64 hex
  characters) when set. Keep the key with the file: a settings file
  restored without it loses its keys (cleared and logged, nothing else).
  `ontology rotate-key` re-seals with a fresh key. On Unix both files are
  created mode 0600; on Windows they inherit the directory, so keep the
  data directory out of shared locations.
* Keys never travel back out: `GET /settings` strips every secret-shaped
  field and returns a masked `*_api_key_hint` instead.
* Applying a provider or model takes effect on the next request — `/ask`,
  `/ask/stream` and `/ingest/analyze` all resolve it per call.

Configure it in the UI (**Réglages**, card **Configuration <provider>**), or over the API:

```bash
curl -s -XPATCH localhost:5000/settings -H 'content-type: application/json' -d '{
  "llm": {
    "active_provider": "infomaniak",
    "infomaniak_api_key": "…",
    "infomaniak_product_id": "101112",
    "infomaniak_model": "mixtral"
  }
}'
```

Supporting endpoints, all of which accept unsaved credentials in the body so
you can validate before saving:

| Endpoint | Purpose |
| -------- | ------- |
| `POST /settings/llm/test` | Probe the provider; echoes the resolved endpoint. |
| `GET  /settings/llm/models?provider=…` | Model catalogue for the stored config. |
| `POST /settings/llm/models` | Same, with credentials supplied in the body. |
| `POST /settings/llm/infomaniak/products` | Resolve the AI Tools `product_id`. |

### Infomaniak AI Tools

Swiss-hosted open-source models behind an OpenAI-compatible API.

1. Create an API token in the Infomaniak manager with the **`ai-tools`**
   scope.
2. Paste it into **Réglages**, card **Configuration Infomaniak**, and click **Détecter** to read
   the `product_id` from `GET https://api.infomaniak.com/1/ai`.
3. Click **Charger les modèles** (`GET {base}/models`), pick one, then
   **Appliquer**.

Requests then go to
`https://api.infomaniak.com/2/ai/{product_id}/openai/v1/chat/completions`.
The base URL is derived from the product id; the "base URL" field is an
advanced override for proxies and staging hosts, and is normally left empty.

The CLI uses whatever the settings file selects; `--model` overrides the
model for one run:

```bash
ontology --data $DATA ask                    "Who wrote about RAG?"
ontology --data $DATA ask --model gpt-4o     "Who wrote about RAG?"
ontology --settings ./staging/settings.json ask "Who wrote about RAG?"
```

## Embeddings (retrieval vectors)

Retrieval scores every sheet twice: lexically (exact words) and by vector.
By default the vector comes from a built-in hashing embedder — fast,
offline, deterministic, but without meaning: « salaire » and « paie » are
not neighbours. A provider's embedding model makes them so, in any
language.

In Settings → LLM, *Vecteurs de recherche*: choose `OpenAI` or
`Infomaniak` and a model from the list (OpenAI: `text-embedding-3-small`,
`-large`; Infomaniak: `mini_lm_l12_v2` — free, 128 tokens a text —,
`bge_multilingual_gemma2`); the provider's key and base URL above are
reused. *Appliquer* saves them. Equivalent `settings.json` keys:
`llm.embedding_provider`, `llm.embedding_model`.

Nothing goes to the provider until someone asks:

- *Tester les embeddings* (`POST /settings/embeddings/test`, the form's
  provider and model, unsaved) sends one text and shows the vectors'
  dimension or the provider's error.
- *Calculer les vecteurs* (`POST /index/vectors`) connects to the saved
  provider — a bad key or model is refused there, not in a job — switches
  the index to it and re-embeds every sheet as a job: a progress bar over
  the sheets, a stop button (the sheets done keep their vector), one at a
  time. The words keep finding every sheet while the rows fill. One
  request per 64 texts, on every core; each text is cut to the model's
  window first (`input_chars`: 300 characters for a MiniLM model, 20 000
  otherwise — a sheet's text starts with its name and description).
- The status line (`GET /index/vectors`) says which embedder the index
  runs on and how many sheets have a vector. Run the job again after an
  import: only the new or changed sheets are sent.
- Vectors are cached under `<data>/embeddings/<model>.bin`. A start reads
  the cache's header for the model and dimension and serves what it holds
  without a request; a sheet the cache does not know scores by its words
  until the next job. A new model is a new cache (the old one is removed).
- A single sheet typed in the web app is embedded on arrival (one small
  request); an import is not — click the button when it is over.
- A request that fails leaves its sheets without a vector score (never a
  wrong one); the next job asks again.
- Cost: one embedding per sheet text, once. On a 31 000-sheet software
  model that is about 4 M tokens (≈ CHF 0.25 with `bge_multilingual_gemma2`,
  ≈ $0.08 with `text-embedding-3-small`), then only what changes.

## Prompt caching

The Anthropic client routes the ontology (stable per knowledge base) into a
separately-cached `system` block via `cache_control: {"type": "ephemeral"}`,
so repeated queries against the same KB pay roughly 10% of the input price
for the cached prefix on subsequent requests within the TTL (5 min default).
Verify hits via `RagAnswer.usage.cache_read_input_tokens`. The minimum
cacheable prefix on Claude Opus 4.7 is 4096 tokens; below that the
breakpoint is silently ignored — no error.

`temperature` is automatically omitted on Claude Opus 4.7 (the API rejects
it with a 400). Older models still receive it.

OpenAI and DeepSeek both perform **automatic** server-side prefix caching
on identical leading content — the `OpenAiModel` folds `cached_context`
into the leading `system` message so byte-stable prefixes pay the cached
rate without any client opt-in. Cache hits are exposed via
`usage.cache_read_input_tokens` (mapped from OpenAI's
`prompt_tokens_details.cached_tokens` and DeepSeek's
`prompt_cache_hit_tokens`).

All HTTP clients retry 408 / 409 / 429 / 5xx with full-jitter
exponential backoff (default 3 retries; configurable via
`with_max_retries`). When the server sends a `retry-after`
header it's honored verbatim.

