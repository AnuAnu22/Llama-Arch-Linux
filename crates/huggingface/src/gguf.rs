//! Minimal GGUF header reader.
//!
//! Only the header is read: the KV metadata is walked (never decoded, so a
//! 250k-token vocabulary costs nothing), and the tensor directory is
//! collected. That is all the app needs to answer "does this file carry an
//! engram/PLE table that llama.cpp keeps on disk, and how big is it?" before
//! downloading the multi-GB payload.
//!
//! The layout follows the GGUF specification
//! (<https://github.com/ggml-org/ggml/blob/master/docs/gguf.md>):
//!
//! ```text
//! magic "GGUF" | version u32 | tensor_count u64 | kv_count u64
//! kv_count × (key string, type u32, value)
//! tensor_count × (name string, n_dims u32, dims u64[n], type u32, offset u64)
//! padding to `general.alignment` (default 32) | tensor data
//! ```

/// The trailing tensor Qwen4 keeps resident on disk instead of in RAM or
/// VRAM: the per-layer input (PLE / engram) vocabulary table. Split GGUFs
/// write it last, so probing the final shard finds it.
pub const ENGRAM_TENSOR: &str = "per_layer_token_embd";

/// GGUF's default tensor-data alignment.
pub const DEFAULT_ALIGNMENT: u64 = 32;

/// One entry of the tensor directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufTensor {
    pub name: String,
    pub dims: Vec<u64>,
    /// `ggml_type` of the tensor (quantization flavor).
    pub ty: u32,
    /// Byte offset of the tensor's data from the start of the data section.
    pub offset: u64,
}

/// The parts of a GGUF header the app relies on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufHeader {
    pub tensors: Vec<GgufTensor>,
    /// `general.alignment` from the metadata (default 32).
    pub alignment: u64,
    /// Offset of the first tensor's data from the start of the file.
    pub data_start: u64,
}

/// Why a header could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GgufError {
    #[error("not a GGUF file")]
    Magic,
    #[error("unsupported GGUF version {0}")]
    Version(u32),
    #[error("truncated header: the sample ends before the tensor directory")]
    Truncated,
    #[error("malformed header: {0}")]
    Malformed(&'static str),
}

/// Parses a GGUF header from the start of a file.
///
/// `Truncated` means the caller sampled less than the header; fetching a
/// larger prefix and retrying is the intended recovery.
pub fn parse_header(bytes: &[u8]) -> Result<GgufHeader, GgufError> {
    let mut cursor = Cursor::new(bytes);
    if cursor.take(4)? != b"GGUF" {
        return Err(GgufError::Magic);
    }
    let version = cursor.u32()?;
    // v2 introduced the 64-bit lengths used below; v3 is the current format.
    if !(2..=3).contains(&version) {
        return Err(GgufError::Version(version));
    }
    let tensor_count = cursor.u64()?;
    let kv_count = cursor.u64()?;

    let mut alignment = DEFAULT_ALIGNMENT;
    for _ in 0..kv_count {
        let key = cursor.string()?;
        let value_type = cursor.u32()?;
        if value_type == KV_U32 && key == b"general.alignment" {
            let value = cursor.u32()?;
            if value > 0 {
                alignment = value as u64;
            }
            continue;
        }
        skip_value(&mut cursor, value_type, 0)?;
    }

    // A directory entry is at least 24 bytes, so an absurd count can only be
    // a malformed file — refuse instead of allocating on its word.
    if tensor_count > 1_000_000 {
        return Err(GgufError::Malformed("tensor count"));
    }
    let mut tensors = Vec::with_capacity(tensor_count.min(4096) as usize);
    for _ in 0..tensor_count {
        let name = String::from_utf8_lossy(cursor.string()?).into_owned();
        let rank = cursor.u32()?;
        if rank > 8 {
            return Err(GgufError::Malformed("tensor rank"));
        }
        let mut dims = Vec::with_capacity(rank as usize);
        for _ in 0..rank {
            dims.push(cursor.u64()?);
        }
        let ty = cursor.u32()?;
        let offset = cursor.u64()?;
        tensors.push(GgufTensor {
            name,
            dims,
            ty,
            offset,
        });
    }

    let data_start = align_up(cursor.pos as u64, alignment);
    Ok(GgufHeader {
        tensors,
        alignment,
        data_start,
    })
}

/// Bytes the engram/PLE table occupies in a file of `file_size` bytes, or
/// `None` when the header has no such tensor.
///
/// Sizes come from the next tensor's offset (or the end of the data section
/// for the trailing tensor), so they are exact regardless of quantization.
pub fn engram_bytes(header: &GgufHeader, file_size: u64) -> Option<u64> {
    let data_bytes = file_size.saturating_sub(header.data_start);
    let mut total: u64 = 0;
    let mut found = false;
    for (index, tensor) in header.tensors.iter().enumerate() {
        if !tensor.name.starts_with(ENGRAM_TENSOR) {
            continue;
        }
        found = true;
        let end = header
            .tensors
            .get(index + 1)
            .map(|next| next.offset)
            .unwrap_or(data_bytes);
        total = total.saturating_add(end.saturating_sub(tensor.offset));
    }
    found.then_some(total)
}

fn align_up(value: u64, alignment: u64) -> u64 {
    let alignment = alignment.max(1);
    value.div_ceil(alignment).saturating_mul(alignment)
}

// GGUF metadata value types.
const KV_U8: u32 = 0;
const KV_I8: u32 = 1;
const KV_U16: u32 = 2;
const KV_I16: u32 = 3;
const KV_U32: u32 = 4;
const KV_I32: u32 = 5;
const KV_F32: u32 = 6;
const KV_BOOL: u32 = 7;
const KV_STRING: u32 = 8;
const KV_ARRAY: u32 = 9;
const KV_U64: u32 = 10;
const KV_I64: u32 = 11;
const KV_F64: u32 = 12;

/// Advances past a metadata value without decoding it.
fn skip_value(cursor: &mut Cursor<'_>, value_type: u32, depth: u32) -> Result<(), GgufError> {
    match value_type {
        KV_U8 | KV_I8 | KV_BOOL => cursor.skip(1),
        KV_U16 | KV_I16 => cursor.skip(2),
        KV_U32 | KV_I32 | KV_F32 => cursor.skip(4),
        KV_U64 | KV_I64 | KV_F64 => cursor.skip(8),
        KV_STRING => {
            let len = cursor.u64()?;
            cursor.skip(len)
        }
        KV_ARRAY => {
            if depth > 2 {
                return Err(GgufError::Malformed("array nesting"));
            }
            let element_type = cursor.u32()?;
            let count = cursor.u64()?;
            for _ in 0..count {
                skip_value(cursor, element_type, depth + 1)?;
            }
            Ok(())
        }
        _ => Err(GgufError::Malformed("value type")),
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], GgufError> {
        let end = self.pos.checked_add(len).ok_or(GgufError::Truncated)?;
        let slice = self.bytes.get(self.pos..end).ok_or(GgufError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn skip(&mut self, len: u64) -> Result<(), GgufError> {
        let len = usize::try_from(len).map_err(|_| GgufError::Truncated)?;
        self.take(len).map(|_| ())
    }

    fn u32(&mut self) -> Result<u32, GgufError> {
        let bytes: [u8; 4] = self
            .take(4)?
            .try_into()
            .map_err(|_| GgufError::Malformed("u32"))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Result<u64, GgufError> {
        let bytes: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| GgufError::Malformed("u64"))?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn string(&mut self) -> Result<&'a [u8], GgufError> {
        let len = self.u64()?;
        let len = usize::try_from(len).map_err(|_| GgufError::Truncated)?;
        self.take(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a GGUF v3 header: a `general.alignment` KV, one string-array KV
    /// (to exercise skipping), then the tensor directory.
    fn header(tensors: &[(&str, &[u64], u32, u64)], file_alignment: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(tensors.len() as u64).to_le_bytes());
        out.extend_from_slice(&2u64.to_le_bytes());

        put_string(&mut out, "general.alignment");
        out.extend_from_slice(&KV_U32.to_le_bytes());
        out.extend_from_slice(&file_alignment.to_le_bytes());

        put_string(&mut out, "tokenizer.ggml.tokens");
        out.extend_from_slice(&KV_ARRAY.to_le_bytes());
        out.extend_from_slice(&KV_STRING.to_le_bytes());
        out.extend_from_slice(&3u64.to_le_bytes());
        for token in ["a", "bc", "def"] {
            put_string(&mut out, token);
        }

        for (name, dims, ty, offset) in tensors {
            put_string(&mut out, name);
            out.extend_from_slice(&(dims.len() as u32).to_le_bytes());
            for dim in *dims {
                out.extend_from_slice(&dim.to_le_bytes());
            }
            out.extend_from_slice(&ty.to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
        }
        out
    }

    fn put_string(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u64).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    #[test]
    fn reads_the_tensor_directory() {
        let bytes = header(&[("blk.0.attn_q.weight", &[2048, 256], 12, 0)], 32);
        let header = parse_header(&bytes).expect("header parses");
        assert_eq!(header.alignment, 32);
        assert_eq!(header.data_start, align_up(bytes.len() as u64, 32));
        assert_eq!(
            header.tensors,
            vec![GgufTensor {
                name: "blk.0.attn_q.weight".to_string(),
                dims: vec![2048, 256],
                ty: 12,
                offset: 0,
            }]
        );
    }

    #[test]
    fn finds_the_trailing_engram_table() {
        // Shard 2 of Qwen4-35B-A3B UD-IQ4_XS: one tensor, nothing else.
        let bytes = header(&[(ENGRAM_TENSOR, &[128, 160_003_584], 20, 0)], 32);
        let header = parse_header(&bytes).expect("header parses");
        let file_size = header.data_start + 11_520_000_000;
        assert_eq!(engram_bytes(&header, file_size), Some(11_520_000_000));
    }

    #[test]
    fn a_model_without_a_table_deducts_nothing() {
        let bytes = header(&[("token_embd.weight", &[2048, 248_320], 13, 0)], 32);
        let header = parse_header(&bytes).expect("header parses");
        assert_eq!(engram_bytes(&header, 1_000_000_000), None);
    }

    #[test]
    fn a_table_followed_by_other_tensors_stays_exact() {
        let bytes = header(
            &[
                ("token_embd.weight", &[2048, 248_320], 13, 0),
                (ENGRAM_TENSOR, &[128, 160_003_584], 20, 500),
                ("output.weight", &[2048, 248_320], 14, 1_000),
            ],
            32,
        );
        let header = parse_header(&bytes).expect("header parses");
        assert_eq!(engram_bytes(&header, 4_000), Some(500));
    }

    #[test]
    fn a_short_sample_is_truncated() {
        let bytes = header(&[("blk.0.attn_q.weight", &[2048, 256], 12, 0)], 32);
        let error = parse_header(&bytes[..bytes.len() - 4]).expect_err("truncated");
        assert_eq!(error, GgufError::Truncated);
    }

    #[test]
    fn a_foreign_file_is_rejected() {
        assert_eq!(parse_header(b"NOPE").expect_err("magic"), GgufError::Magic);
        assert_eq!(
            parse_header(b"GGUF\x01\x00\x00\x00").expect_err("version"),
            GgufError::Version(1)
        );
    }
}
