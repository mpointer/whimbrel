//! Where sealed chunks go and come from. The engine knows nothing about R2, the Worker or a file
//! container; phase 2's uploader and the file backup are implementations of these two traits.

use std::collections::HashMap;

use crate::error::{BackupError, Result};

pub trait ChunkSink {
    /// Whether a chunk with this id is already stored (a chunk that did not change is not sent again).
    fn has_chunk(&mut self, id: &str) -> Result<bool>;
    /// Stores a sealed chunk. Putting an id that exists is a no-op.
    fn put_chunk(&mut self, id: &str, sealed: &[u8]) -> Result<()>;
}

pub trait ChunkSource {
    fn get_chunk(&mut self, id: &str) -> Result<Vec<u8>>;
}

/// Chunks in memory. For tests and for a caller that wants to look before it writes.
#[derive(Default, Debug)]
pub struct MemoryStore {
    pub chunks: HashMap<String, Vec<u8>>,
    /// How many `put_chunk` calls stored something new.
    pub puts: usize,
}

impl ChunkSink for MemoryStore {
    fn has_chunk(&mut self, id: &str) -> Result<bool> {
        Ok(self.chunks.contains_key(id))
    }
    fn put_chunk(&mut self, id: &str, sealed: &[u8]) -> Result<()> {
        if self
            .chunks
            .insert(id.to_string(), sealed.to_vec())
            .is_none()
        {
            self.puts += 1;
        }
        Ok(())
    }
}

impl ChunkSource for MemoryStore {
    fn get_chunk(&mut self, id: &str) -> Result<Vec<u8>> {
        self.chunks
            .get(id)
            .cloned()
            .ok_or_else(|| BackupError::MissingChunk(id.to_string()))
    }
}
