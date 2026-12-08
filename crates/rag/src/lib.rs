// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! RAG pipeline: query -> retrieve -> render context -> call LLM -> answer.
//!
//! The pipeline is split into composable stages so callers can swap any of
//! them. The default implementation:
//!
//! 1. Routes the user query to [`HybridIndex::retrieve`].
//! 2. Renders the resulting [`Subgraph`] into a deterministic, ontology-aware
//!    prompt fragment via [`PromptBuilder`].
//! 3. Sends the assembled messages to a [`LanguageModel`] implementation.
//!
//! Two LLM clients are bundled: an in-memory [`EchoModel`] for tests, and an
//! HTTP [`AnthropicModel`] for production use against the Claude Messages API.

pub mod embed;
pub mod extract;
pub mod model;
pub mod pipeline;
pub mod prompt;

pub use embed::{input_chars, EmbedError, RemoteEmbedder, BATCH as EMBED_BATCH};
pub use extract::{attach_conflicts, extract_proposal, extract_proposal_with, ExtractError};
pub use model::{
    infomaniak_base_url, v1_api_url, AnthropicModel, EchoModel, LanguageModel, LlmError,
    LlmRequest, LlmResponse, LlmStream, Message, OpenAiModel, Role, StreamChunk, TokenUsage,
};
pub use pipeline::{
    render_history, AskRequest, GeneratedRule, OntologyGenError, RagAnswer, RagPipeline, RagStream,
    RagStreamEvent, Turn,
};
pub use prompt::PromptBuilder;
