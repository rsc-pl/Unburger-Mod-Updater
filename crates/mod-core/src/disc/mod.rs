use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crc32fast::Hasher as Crc32Hasher;
use flate2::read::DeflateDecoder;
use md5::Md5;
use oxidelta::compress::decoder::DeltaDecoder;
use oxidelta::vcdiff::decoder::{DecodeError, SourceProvider};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::catalog::schema::{BinaryPatchFormat, DiscMeta, ValidDump};
use crate::error::{CoreError, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscHashes {
    pub size_bytes: u64,
    pub sha256: String,
    pub md5: String,
    pub crc32: String,
    pub detected_disc_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CueTrackRef {
    pub index: u8,
    pub filename: String,
    pub mode: String,
}

pub fn compute_disc_hashes(path: &Path) -> Result<DiscHashes> {
    let mut file = File::open(path)?;
    let size_bytes = file.metadata()?.len();

    let mut sha = Sha256::new();
    let mut md5 = Md5::new();
    let mut crc = Crc32Hasher::new();

    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        sha.update(chunk);
        md5.update(chunk);
        crc.update(chunk);
    }

    let detected_disc_id = sniff_disc_id(path).ok().flatten();

    Ok(DiscHashes {
        size_bytes,
        sha256: hex::encode(sha.finalize()),
        md5: hex::encode(md5.finalize()),
        crc32: format!("{:08x}", crc.finalize()),
        detected_disc_id,
    })
}

pub fn verify_source_disc<'a>(
    hashes: &DiscHashes,
    meta: &'a DiscMeta,
) -> Result<&'a ValidDump> {
    for dump in &meta.valid_dumps {
        let sha_ok = dump
            .sha256
            .as_deref()
            .is_none_or(|expected| expected.eq_ignore_ascii_case(&hashes.sha256));
        let md5_ok = dump
            .md5
            .as_deref()
            .is_none_or(|expected| expected.eq_ignore_ascii_case(&hashes.md5));
        let crc_ok = dump
            .crc32
            .as_deref()
            .is_none_or(|expected| expected.eq_ignore_ascii_case(&hashes.crc32));

        let has_any_hash = dump.sha256.is_some() || dump.md5.is_some() || dump.crc32.is_some();
        if has_any_hash && sha_ok && md5_ok && crc_ok {
            return Ok(dump);
        }
    }

    let expected_labels: Vec<&str> = meta.valid_dumps.iter().map(|d| d.label.as_str()).collect();
    let found_id = hashes
        .detected_disc_id
        .as_deref()
        .unwrap_or("unknown");
    Err(CoreError::SourceDiscMismatch(format!(
        "detected disc ID '{found_id}', SHA-256 {}; expected one of: {}",
        hashes.sha256,
        expected_labels.join(", ")
    )))
}

pub fn sniff_disc_id(path: &Path) -> Result<Option<String>> {
    let mut file = File::open(path)?;
    let max_scan = file.metadata()?.len().min(2 * 1024 * 1024) as usize;
    let mut buf = vec![0u8; max_scan];
    file.read_exact(&mut buf)?;

    if let Some(id) = find_ascii_disc_id(&buf) {
        return Ok(Some(id));
    }
    Ok(None)
}

fn find_ascii_disc_id(data: &[u8]) -> Option<String> {
    const PREFIXES: &[&[u8]] = &[
        b"ULJM-", b"ULJS-", b"ULUS-", b"ULES-", b"UCJM-", b"UCJS-", b"UCUS-", b"UCES-", b"NPJH-",
        b"NPUH-", b"NPEH-", b"SLPS_", b"SLPM_", b"SLUS_", b"SLES_", b"SCPS_", b"SCUS_", b"SCES_",
        b"SLPS-", b"SLPM-", b"SLUS-", b"SLES-",
    ];

    for prefix in PREFIXES {
        if let Some(pos) = data.windows(prefix.len()).position(|w| w == *prefix) {
            let tail = &data[pos..data.len().min(pos + 12)];
            let cleaned: String = tail
                .iter()
                .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
                .map(|&b| b as char)
                .collect();
            if cleaned.len() >= 9 {
                let normalized = cleaned.replace('_', "-").replace('.', "");
                return Some(normalized);
            }
        }
    }
    None
}

pub fn decompress_cso(cso_path: &Path, iso_out_path: &Path) -> Result<u64> {
    let mut input = File::open(cso_path)?;
    let mut header = [0u8; 24];
    input.read_exact(&mut header)?;

    if &header[0..4] != b"CISO" {
        return Err(CoreError::Patch("invalid CSO magic header".to_string()));
    }

    let total_bytes = u64::from_le_bytes(header[8..16].try_into().unwrap());
    let block_size = u32::from_le_bytes(header[16..20].try_into().unwrap()) as usize;
    let version = header[20];
    let index_shift = header[21];

    if block_size == 0 || version > 1 {
        return Err(CoreError::Patch(format!(
            "unsupported CSO header (block_size={block_size}, version={version})"
        )));
    }

    let total_blocks = total_bytes.div_ceil(block_size as u64) as usize;
    let mut index_raw = vec![0u8; (total_blocks + 1) * 4];
    input.read_exact(&mut index_raw)?;

    let mut index = Vec::with_capacity(total_blocks + 1);
    for chunk in index_raw.chunks_exact(4) {
        index.push(u32::from_le_bytes(chunk.try_into().unwrap()));
    }

    if let Some(parent) = iso_out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let out_file = File::create(iso_out_path)?;
    let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
    let mut written = 0u64;

    for b in 0..total_blocks {
        let entry = index[b];
        let next_entry = index[b + 1];
        let is_plain = (entry & 0x8000_0000) != 0;
        let offset = u64::from(entry & 0x7FFF_FFFF) << index_shift;
        let next_offset = u64::from(next_entry & 0x7FFF_FFFF) << index_shift;

        if next_offset < offset {
            return Err(CoreError::Patch(format!(
                "corrupt CSO block index at block {b}"
            )));
        }
        let read_len = (next_offset - offset) as usize;
        input.seek(SeekFrom::Start(offset))?;
        let mut raw_block = vec![0u8; read_len];
        input.read_exact(&mut raw_block)?;

        let remaining = (total_bytes - written) as usize;
        let expected_len = remaining.min(block_size);

        if is_plain {
            let take = expected_len.min(raw_block.len());
            writer.write_all(&raw_block[..take])?;
            written += take as u64;
        } else {
            let mut decoder = DeflateDecoder::new(&raw_block[..]);
            let mut out_block = Vec::with_capacity(block_size);
            decoder.read_to_end(&mut out_block)?;
            let take = expected_len.min(out_block.len());
            writer.write_all(&out_block[..take])?;
            written += take as u64;
        }
    }

    writer.flush()?;
    Ok(written)
}

pub fn parse_cue_files(cue_path: &Path) -> Result<Vec<CueTrackRef>> {
    let text = fs::read_to_string(cue_path)?;
    let mut refs = Vec::new();
    let mut track_idx = 0u8;

    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.to_ascii_uppercase().starts_with("FILE ") {
            continue;
        }
        let rest = trimmed[5..].trim();
        let (filename, mode) = if let Some(stripped) = rest.strip_prefix('"') {
            let Some(end_q) = stripped.find('"') else {
                continue;
            };
            let fname = stripped[..end_q].to_string();
            let mode = stripped[end_q + 1..].trim().to_string();
            (fname, mode)
        } else {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let fname = parts.next().unwrap_or("").to_string();
            let mode = parts.next().unwrap_or("BINARY").trim().to_string();
            (fname, mode)
        };
        if !filename.is_empty() {
            track_idx += 1;
            refs.push(CueTrackRef {
                index: track_idx,
                filename,
                mode,
            });
        }
    }

    if refs.is_empty() {
        return Err(CoreError::Patch(format!(
            "no FILE entries found in CUE sheet: {}",
            cue_path.display()
        )));
    }
    Ok(refs)
}

pub fn rewrite_cue_sheet(
    src_cue: &Path,
    dest_cue: &Path,
    target_file_index: u8,
    new_bin_filename: &str,
) -> Result<()> {
    let text = fs::read_to_string(src_cue)?;
    let mut out = String::with_capacity(text.len() + 64);
    let mut seen_files = 0u8;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.to_ascii_uppercase().starts_with("FILE ") {
            seen_files += 1;
            if seen_files == target_file_index {
                let mode = trimmed
                    .rsplit_once('"')
                    .map(|(_, tail)| tail.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("BINARY");
                out.push_str(&format!("FILE \"{new_bin_filename}\" {mode}\n"));
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }

    if let Some(parent) = dest_cue.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(dest_cue, out)?;
    Ok(())
}

pub fn apply_binary_patch(
    format: BinaryPatchFormat,
    source_path: &Path,
    patch_path: &Path,
    output_path: &Path,
) -> Result<PathBuf> {
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_output = output_path.with_extension("patching.tmp");
    if tmp_output.exists() {
        let _ = fs::remove_file(&tmp_output);
    }

    let res = match format {
        BinaryPatchFormat::Xdelta3 => apply_xdelta3(source_path, patch_path, &tmp_output),
        BinaryPatchFormat::Ppf => apply_ppf(source_path, patch_path, &tmp_output),
        BinaryPatchFormat::Bps => apply_bps(source_path, patch_path, &tmp_output),
        BinaryPatchFormat::Ips => apply_ips(source_path, patch_path, &tmp_output),
    };

    if let Err(err) = res {
        let _ = fs::remove_file(&tmp_output);
        return Err(err);
    }

    fs::rename(&tmp_output, output_path)?;
    Ok(output_path.to_path_buf())
}

struct FileSource {
    file: File,
    len: u64,
}

impl FileSource {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }
}

impl SourceProvider for FileSource {
    fn read_source(&mut self, offset: u64, buf: &mut [u8]) -> std::result::Result<usize, DecodeError> {
        if offset >= self.len {
            return Ok(0);
        }
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(DecodeError::Io)?;
        let mut total = 0usize;
        while total < buf.len() {
            let n = self.file.read(&mut buf[total..]).map_err(DecodeError::Io)?;
            if n == 0 {
                break;
            }
            total += n;
        }
        Ok(total)
    }

    fn source_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

fn apply_xdelta3(source_path: &Path, patch_path: &Path, output_path: &Path) -> Result<()> {
    let mut source = FileSource::open(source_path)?;
    let patch_file = File::open(patch_path)?;
    let patch_reader = BufReader::with_capacity(64 * 1024, patch_file);
    let out_file = File::create(output_path)?;
    let mut out_writer = BufWriter::with_capacity(256 * 1024, out_file);

    let mut decoder = DeltaDecoder::new(patch_reader);
    decoder
        .decode_to(&mut source, &mut out_writer)
        .map_err(|e| CoreError::Patch(format!("xdelta3 decode failed: {e}")))?;
    out_writer.flush()?;
    Ok(())
}

fn apply_ips(source_path: &Path, patch_path: &Path, output_path: &Path) -> Result<()> {
    let mut output = fs::read(source_path)?;
    let patch = fs::read(patch_path)?;

    if patch.len() < 8 || &patch[0..5] != b"PATCH" {
        return Err(CoreError::Patch("invalid IPS header".to_string()));
    }

    let mut pos = 5usize;
    while pos + 3 <= patch.len() {
        if &patch[pos..pos + 3] == b"EOF" {
            pos += 3;
            if pos + 3 == patch.len() {
                let trunc_len = ((patch[pos] as usize) << 16)
                    | ((patch[pos + 1] as usize) << 8)
                    | (patch[pos + 2] as usize);
                output.truncate(trunc_len);
            }
            fs::write(output_path, &output)?;
            return Ok(());
        }

        if pos + 5 > patch.len() {
            return Err(CoreError::Patch("truncated IPS record".to_string()));
        }
        let offset = ((patch[pos] as usize) << 16)
            | ((patch[pos + 1] as usize) << 8)
            | (patch[pos + 2] as usize);
        let size = u16::from_be_bytes([patch[pos + 3], patch[pos + 4]]) as usize;
        pos += 5;

        if size == 0 {
            if pos + 3 > patch.len() {
                return Err(CoreError::Patch("truncated IPS RLE record".to_string()));
            }
            let rle_len = u16::from_be_bytes([patch[pos], patch[pos + 1]]) as usize;
            let value = patch[pos + 2];
            pos += 3;
            if offset + rle_len > output.len() {
                output.resize(offset + rle_len, 0);
            }
            output[offset..offset + rle_len].fill(value);
        } else {
            if pos + size > patch.len() {
                return Err(CoreError::Patch("truncated IPS payload".to_string()));
            }
            if offset + size > output.len() {
                output.resize(offset + size, 0);
            }
            output[offset..offset + size].copy_from_slice(&patch[pos..pos + size]);
            pos += size;
        }
    }

    Err(CoreError::Patch("missing IPS EOF marker".to_string()))
}

fn apply_ppf(source_path: &Path, patch_path: &Path, output_path: &Path) -> Result<()> {
    fs::copy(source_path, output_path)?;
    let mut out = fs::OpenOptions::new().read(true).write(true).open(output_path)?;
    let patch = fs::read(patch_path)?;

    if patch.len() < 56 {
        return Err(CoreError::Patch("PPF patch too short".to_string()));
    }

    let version = match &patch[0..5] {
        b"PPF10" => 1u8,
        b"PPF20" => 2u8,
        b"PPF30" => 3u8,
        _ => return Err(CoreError::Patch("unrecognized PPF header".to_string())),
    };

    let mut pos = match version {
        1 => 56usize,
        2 => {
            if patch.len() < 1084 {
                return Err(CoreError::Patch("truncated PPF2 header".to_string()));
            }
            let expected_size = u32::from_le_bytes(patch[56..60].try_into().unwrap()) as u64;
            let actual_size = out.metadata()?.len();
            if expected_size != actual_size {
                return Err(CoreError::Patch(format!(
                    "PPF2 source file size mismatch: expected {expected_size}, got {actual_size}"
                )));
            }
            1084usize
        }
        3 => {
            if patch.len() < 60 {
                return Err(CoreError::Patch("truncated PPF3 header".to_string()));
            }
            let imagetype = patch[56];
            let blockcheck = patch[57];
            let mut offset = 60usize;
            if blockcheck != 0 {
                if patch.len() < offset + 1024 {
                    return Err(CoreError::Patch("truncated PPF3 blockcheck".to_string()));
                }
                let check_addr: u64 = if imagetype == 1 { 0x80A0 } else { 0x9320 };
                let mut src_block = [0u8; 1024];
                out.seek(SeekFrom::Start(check_addr))?;
                out.read_exact(&mut src_block)?;
                if src_block != patch[offset..offset + 1024] {
                    return Err(CoreError::Patch(
                        "PPF3 block check failed (wrong source image)".to_string(),
                    ));
                }
                offset += 1024;
            }
            offset
        }
        _ => unreachable!(),
    };

    let undo_present = version == 3 && patch[58] != 0;
    let end = if patch.len() >= 18 && &patch[patch.len() - 18..patch.len() - 4] == b"@END_FILE_ID.D" {
        patch.len()
    } else if let Some(diz_pos) = patch.windows(16).rposition(|w| w == b"@BEGIN_FILE_ID.D") {
        diz_pos
    } else {
        patch.len()
    };

    while pos < end {
        let (target_offset, count) = if version == 3 {
            if pos + 9 > end {
                return Err(CoreError::Patch("truncated PPF3 record".to_string()));
            }
            let off = u64::from_le_bytes(patch[pos..pos + 8].try_into().unwrap());
            let len = patch[pos + 8] as usize;
            pos += 9;
            (off, len)
        } else {
            if pos + 5 > end {
                return Err(CoreError::Patch("truncated PPF1/2 record".to_string()));
            }
            let off = u32::from_le_bytes(patch[pos..pos + 4].try_into().unwrap()) as u64;
            let len = patch[pos + 4] as usize;
            pos += 5;
            (off, len)
        };

        let stride = if undo_present { count * 2 } else { count };
        if pos + stride > end {
            return Err(CoreError::Patch("truncated PPF data payload".to_string()));
        }
        out.seek(SeekFrom::Start(target_offset))?;
        out.write_all(&patch[pos..pos + count])?;
        pos += stride;
    }

    out.flush()?;
    Ok(())
}

fn read_bps_varint(data: &[u8], pos: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 1u64;
    loop {
        if *pos >= data.len() {
            return Err(CoreError::Patch("unexpected EOF in BPS varint".to_string()));
        }
        let byte = data[*pos];
        *pos += 1;
        value = value
            .checked_add(u64::from(byte & 0x7F).saturating_mul(shift))
            .ok_or_else(|| CoreError::Patch("BPS varint overflow".to_string()))?;
        if (byte & 0x80) != 0 {
            return Ok(value);
        }
        shift = shift
            .checked_shl(7)
            .ok_or_else(|| CoreError::Patch("BPS varint shift overflow".to_string()))?;
        value = value
            .checked_add(shift)
            .ok_or_else(|| CoreError::Patch("BPS varint overflow".to_string()))?;
    }
}

fn crc32_file_streaming(path: &Path) -> Result<(u64, u32)> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut hasher = Crc32Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok((size, hasher.finalize()))
}

fn copy_file_range_streaming(
    src: &mut File,
    src_off: u64,
    dst: &mut File,
    dst_off: u64,
    mut remaining: u64,
    dst_crc: &mut Crc32Hasher,
    buf: &mut [u8],
) -> Result<()> {
    let mut s_pos = src_off;
    let mut d_pos = dst_off;
    while remaining > 0 {
        let chunk_len = (remaining as usize).min(buf.len());
        src.seek(SeekFrom::Start(s_pos))?;
        src.read_exact(&mut buf[..chunk_len])?;
        dst.seek(SeekFrom::Start(d_pos))?;
        dst.write_all(&buf[..chunk_len])?;
        dst_crc.update(&buf[..chunk_len]);
        s_pos += chunk_len as u64;
        d_pos += chunk_len as u64;
        remaining -= chunk_len as u64;
    }
    Ok(())
}

fn apply_bps(source_path: &Path, patch_path: &Path, output_path: &Path) -> Result<()> {
    let patch = fs::read(patch_path)?;

    if patch.len() < 16 || &patch[0..4] != b"BPS1" {
        return Err(CoreError::Patch("invalid BPS header".to_string()));
    }

    let footer_start = patch.len() - 12;
    let expected_src_crc =
        u32::from_le_bytes(patch[footer_start..footer_start + 4].try_into().unwrap());
    let expected_dst_crc =
        u32::from_le_bytes(patch[footer_start + 4..footer_start + 8].try_into().unwrap());
    let expected_patch_crc =
        u32::from_le_bytes(patch[footer_start + 8..footer_start + 12].try_into().unwrap());

    let actual_patch_crc = crc32fast::hash(&patch[..patch.len() - 4]);
    if actual_patch_crc != expected_patch_crc {
        return Err(CoreError::Patch(
            "corrupt BPS patch (CRC32 mismatch)".to_string(),
        ));
    }

    let (actual_src_size, actual_src_crc) = crc32_file_streaming(source_path)?;
    if actual_src_crc != expected_src_crc {
        return Err(CoreError::Patch(
            "BPS source CRC32 mismatch (wrong source file)".to_string(),
        ));
    }

    let mut pos = 4usize;
    let src_size = read_bps_varint(&patch, &mut pos)?;
    let dst_size = read_bps_varint(&patch, &mut pos)?;
    let meta_size = read_bps_varint(&patch, &mut pos)? as usize;

    if src_size != actual_src_size {
        return Err(CoreError::Patch(format!(
            "BPS source size mismatch: expected {src_size}, got {actual_src_size}"
        )));
    }
    pos = pos
        .checked_add(meta_size)
        .filter(|&p| p <= footer_start)
        .ok_or_else(|| CoreError::Patch("invalid BPS metadata size".to_string()))?;

    let mut src_file = File::open(source_path)?;
    let mut out_file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(output_path)?;

    let mut buf = vec![0u8; 256 * 1024];
    let mut dst_crc = Crc32Hasher::new();
    let mut out_offset = 0u64;
    let mut src_rel_offset: i64 = 0;
    let mut dst_rel_offset: i64 = 0;

    while pos < footer_start {
        let cmd = read_bps_varint(&patch, &mut pos)?;
        let action = cmd & 3;
        let length = (cmd >> 2) + 1;

        if out_offset.saturating_add(length) > dst_size {
            return Err(CoreError::Patch("BPS write exceeds target size".to_string()));
        }

        match action {
            0 => {
                if out_offset.saturating_add(length) > actual_src_size {
                    return Err(CoreError::Patch("BPS SourceRead out of bounds".to_string()));
                }
                copy_file_range_streaming(
                    &mut src_file,
                    out_offset,
                    &mut out_file,
                    out_offset,
                    length,
                    &mut dst_crc,
                    &mut buf,
                )?;
                out_offset += length;
            }
            1 => {
                let len_usize = length as usize;
                if pos.saturating_add(len_usize) > footer_start {
                    return Err(CoreError::Patch("BPS TargetRead out of bounds".to_string()));
                }
                let slice = &patch[pos..pos + len_usize];
                out_file.seek(SeekFrom::Start(out_offset))?;
                out_file.write_all(slice)?;
                dst_crc.update(slice);
                pos += len_usize;
                out_offset += length;
            }
            2 => {
                let raw = read_bps_varint(&patch, &mut pos)?;
                let delta = (raw >> 1) as i64;
                if (raw & 1) != 0 {
                    src_rel_offset -= delta;
                } else {
                    src_rel_offset += delta;
                }
                if src_rel_offset < 0
                    || (src_rel_offset as u64).saturating_add(length) > actual_src_size
                {
                    return Err(CoreError::Patch("BPS SourceCopy out of bounds".to_string()));
                }
                copy_file_range_streaming(
                    &mut src_file,
                    src_rel_offset as u64,
                    &mut out_file,
                    out_offset,
                    length,
                    &mut dst_crc,
                    &mut buf,
                )?;
                src_rel_offset += length as i64;
                out_offset += length;
            }
            3 => {
                let raw = read_bps_varint(&patch, &mut pos)?;
                let delta = (raw >> 1) as i64;
                if (raw & 1) != 0 {
                    dst_rel_offset -= delta;
                } else {
                    dst_rel_offset += delta;
                }
                if dst_rel_offset < 0 {
                    return Err(CoreError::Patch(
                        "BPS TargetCopy negative offset".to_string(),
                    ));
                }
                let mut remaining = length;
                while remaining > 0 {
                    let read_pos = dst_rel_offset as u64;
                    if read_pos >= out_offset {
                        return Err(CoreError::Patch(
                            "BPS TargetCopy out of bounds".to_string(),
                        ));
                    }
                    let non_overlap = (out_offset - read_pos).min(remaining).min(buf.len() as u64);
                    let n = non_overlap as usize;
                    out_file.seek(SeekFrom::Start(read_pos))?;
                    out_file.read_exact(&mut buf[..n])?;
                    out_file.seek(SeekFrom::Start(out_offset))?;
                    out_file.write_all(&buf[..n])?;
                    dst_crc.update(&buf[..n]);
                    out_offset += non_overlap;
                    dst_rel_offset += non_overlap as i64;
                    remaining -= non_overlap;
                }
            }
            _ => unreachable!(),
        }
    }

    out_file.flush()?;
    let actual_dst_crc = dst_crc.finalize();
    if actual_dst_crc != expected_dst_crc {
        let _ = fs::remove_file(output_path);
        return Err(CoreError::Patch("BPS output CRC32 mismatch".to_string()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use oxidelta::compress::encoder::{self, CompressOptions};
    use tempfile::tempdir;

    use super::*;

    fn encode_bps_varint(mut n: u64, out: &mut Vec<u8>) {
        loop {
            let x = (n & 0x7F) as u8;
            n >>= 7;
            if n == 0 {
                out.push(0x80 | x);
                break;
            }
            out.push(x);
            n -= 1;
        }
    }

    #[test]
    fn streaming_xdelta3_roundtrip_and_disc_id_sniff() {
        let dir = tempdir().unwrap();
        let src_path = dir.path().join("orig.iso");
        let patch_path = dir.path().join("tr.xdelta");
        let out_path = dir.path().join("patched.iso");

        let mut src = vec![0u8; 4096];
        src[128..138].copy_from_slice(b"NPJH-50636");
        src[1000..1011].copy_from_slice(b"Hello World");
        let mut dst = src.clone();
        dst[1000..1011].copy_from_slice(b"Witaj Swiat");

        fs::write(&src_path, &src).unwrap();
        let mut delta = Vec::new();
        encoder::encode_all(&mut delta, &src, &dst, CompressOptions::default()).unwrap();
        fs::write(&patch_path, &delta).unwrap();

        let hashes = compute_disc_hashes(&src_path).unwrap();
        assert_eq!(hashes.detected_disc_id.as_deref(), Some("NPJH-50636"));

        apply_binary_patch(BinaryPatchFormat::Xdelta3, &src_path, &patch_path, &out_path).unwrap();
        assert_eq!(fs::read(&out_path).unwrap(), dst);
    }

    #[test]
    fn applies_ips_ppf3_and_bps_patches() {
        let dir = tempdir().unwrap();
        let src_path = dir.path().join("src.bin");
        let src = b"ABCDEFGH12345678".to_vec();
        fs::write(&src_path, &src).unwrap();

        let mut ips = b"PATCH".to_vec();
        ips.extend_from_slice(&[0x00, 0x00, 0x02, 0x00, 0x03]);
        ips.extend_from_slice(b"XYZ");
        ips.extend_from_slice(b"EOF");
        let ips_path = dir.path().join("p.ips");
        let ips_out = dir.path().join("ips.bin");
        fs::write(&ips_path, &ips).unwrap();
        apply_binary_patch(BinaryPatchFormat::Ips, &src_path, &ips_path, &ips_out).unwrap();
        assert_eq!(fs::read(&ips_out).unwrap(), b"ABXYZFGH12345678");

        let mut ppf = vec![0u8; 60];
        ppf[0..5].copy_from_slice(b"PPF30");
        ppf[5] = 0x02;
        ppf.extend_from_slice(&8u64.to_le_bytes());
        ppf.push(4);
        ppf.extend_from_slice(b"9999");
        let ppf_path = dir.path().join("p.ppf");
        let ppf_out = dir.path().join("ppf.bin");
        fs::write(&ppf_path, &ppf).unwrap();
        apply_binary_patch(BinaryPatchFormat::Ppf, &src_path, &ppf_path, &ppf_out).unwrap();
        assert_eq!(fs::read(&ppf_out).unwrap(), b"ABCDEFGH99995678");

        let dst = b"ABCDEFGHXXXX5678".to_vec();
        let mut bps = b"BPS1".to_vec();
        encode_bps_varint(src.len() as u64, &mut bps);
        encode_bps_varint(dst.len() as u64, &mut bps);
        encode_bps_varint(0, &mut bps);
        encode_bps_varint((8 - 1) << 2, &mut bps);
        encode_bps_varint(((4 - 1) << 2) | 1, &mut bps);
        bps.extend_from_slice(b"XXXX");
        encode_bps_varint((4 - 1) << 2, &mut bps);
        bps.extend_from_slice(&crc32fast::hash(&src).to_le_bytes());
        bps.extend_from_slice(&crc32fast::hash(&dst).to_le_bytes());
        let patch_crc = crc32fast::hash(&bps);
        bps.extend_from_slice(&patch_crc.to_le_bytes());

        let bps_path = dir.path().join("p.bps");
        let bps_out = dir.path().join("bps.bin");
        fs::write(&bps_path, &bps).unwrap();
        apply_binary_patch(BinaryPatchFormat::Bps, &src_path, &bps_path, &bps_out).unwrap();
        assert_eq!(fs::read(&bps_out).unwrap(), dst);
    }

    #[test]
    fn decompresses_cso_and_rewrites_cue() {
        let dir = tempdir().unwrap();
        let block_a = vec![0x41u8; 2048];
        let block_b = vec![0x42u8; 2048];
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&block_a).unwrap();
        let comp_a = enc.finish().unwrap();

        let header_and_idx_len = 24 + 3 * 4;
        let off0 = header_and_idx_len as u32;
        let off1 = off0 + comp_a.len() as u32;
        let off2 = off1 + block_b.len() as u32;

        let mut cso = Vec::new();
        cso.extend_from_slice(b"CISO");
        cso.extend_from_slice(&24u32.to_le_bytes());
        cso.extend_from_slice(&4096u64.to_le_bytes());
        cso.extend_from_slice(&2048u32.to_le_bytes());
        cso.push(1);
        cso.push(0);
        cso.extend_from_slice(&[0, 0]);
        cso.extend_from_slice(&off0.to_le_bytes());
        cso.extend_from_slice(&(off1 | 0x8000_0000).to_le_bytes());
        cso.extend_from_slice(&off2.to_le_bytes());
        cso.extend_from_slice(&comp_a);
        cso.extend_from_slice(&block_b);

        let cso_path = dir.path().join("game.cso");
        let iso_path = dir.path().join("game.iso");
        fs::write(&cso_path, &cso).unwrap();
        let written = decompress_cso(&cso_path, &iso_path).unwrap();
        assert_eq!(written, 4096);
        let iso = fs::read(&iso_path).unwrap();
        assert_eq!(&iso[..2048], &block_a[..]);
        assert_eq!(&iso[2048..], &block_b[..]);

        let cue_in = dir.path().join("orig.cue");
        let cue_out = dir.path().join("patched.cue");
        fs::write(
            &cue_in,
            "FILE \"orig.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let refs = parse_cue_files(&cue_in).unwrap();
        assert_eq!(refs[0].filename, "orig.bin");
        rewrite_cue_sheet(&cue_in, &cue_out, 1, "Game [PL].bin").unwrap();
        let rewritten = fs::read_to_string(&cue_out).unwrap();
        assert!(rewritten.contains("FILE \"Game [PL].bin\" BINARY"));
    }
}
