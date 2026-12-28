//! Semantic search storage: chunking, embedding, and the vector store and its nearest-neighbour
//! search.

pub mod chunker;
pub mod embed;
pub(crate) mod search;
pub mod store;
