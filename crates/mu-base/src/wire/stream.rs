//! Async bidirectional framing and optional RFC 7692 raw-deflate compression for the mu wire.
//!
//! Both ends begin in `JsonLines` mode for the `Hello` line. When the negotiated handshake enables
//! `deflate-v1`, both sides call `enable_deflate_v1()` immediately after the hello line; any bytes
//! already buffered past the hello newline are fed directly into the compressed decoder.

pub use super::codec::Direction;
use super::codec::{
    CursorErr, DecodeStep, DecoderState, EncoderState, TAG_JSON, WIRE_DICT, push_varint, read_varint_u64,
};
use super::{ClientLine, is_sensitive_client_line, to_line};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress};
use serde::Serialize;
use serde_json::Value;
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

/// Sync-flush trailer appended by raw deflate `FlushCompress::Sync`, stripped on the wire (RFC 7692).
const SYNC_TRAILER: [u8; 4] = [0x00, 0x00, 0xFF, 0xFF];
const DEFLATE_LEVEL: u32 = 6;
const COMPACT_THRESHOLD: usize = 32 * 1024;
const CHUNK_FLUSH_BYTES: usize = 64 * 1024;
const DECODE_HEADROOM: usize = 64 * 1024;
const HARD_MAX_INFLATE: usize = 64 * 1024 * 1024 + DECODE_HEADROOM;
const HARD_MAX_CHUNK: usize = 128 * 1024 * 1024;

#[derive(Debug)]
pub enum ReadFrame {
    Value(Value),
    Bad(String),
    Oversized,
    Eof,
}

enum ReadMode {
    JsonLines {
        skipping: bool,
        scanned: usize,
    },
    DeflateV1 {
        decomp: Box<Decompress>,
        decoded: Vec<u8>,
        decoded_pos: usize,
        decoder: Box<DecoderState>,
        inflate_scratch: Vec<u8>,
        skip_uncompressed: usize,
    },
}

/// Cancel-safe async wire reader supporting plain JSON lines and `deflate-v1`.
pub struct WireReader<R> {
    reader: R,
    raw_buf: Vec<u8>,
    raw_pos: usize,
    max_frame: usize,
    mode: ReadMode,
}

impl<R: AsyncRead + Unpin> WireReader<R> {
    pub fn new(reader: R, max_frame: usize) -> Self {
        Self {
            reader,
            raw_buf: Vec::with_capacity(8192),
            raw_pos: 0,
            max_frame,
            mode: ReadMode::JsonLines { skipping: false, scanned: 0 },
        }
    }

    pub fn set_max_frame(&mut self, max_frame: usize) {
        self.max_frame = max_frame;
    }

    /// Switches from plain JSON lines to `deflate-v1` right after reading the hello line.
    /// Any bytes already buffered after the hello newline stay queued for the compressed stream.
    pub fn enable_deflate_v1(&mut self, direction: Direction) {
        if self.raw_pos > 0 {
            self.raw_buf.drain(..self.raw_pos);
            self.raw_pos = 0;
        }
        let mut decomp = Box::new(Decompress::new(false));
        decomp.set_dictionary(WIRE_DICT).expect("WIRE_DICT fits within raw deflate window");
        self.mode = ReadMode::DeflateV1 {
            decomp,
            decoded: Vec::with_capacity(16 * 1024),
            decoded_pos: 0,
            decoder: Box::new(DecoderState::new(direction)),
            inflate_scratch: vec![0u8; 32 * 1024],
            skip_uncompressed: 0,
        };
    }

    /// Whether another complete frame is already buffered without reading from the underlying stream.
    pub fn has_buffered(&self) -> bool {
        let unread = &self.raw_buf[self.raw_pos..];
        match &self.mode {
            ReadMode::JsonLines { .. } => unread.contains(&b'\n'),
            ReadMode::DeflateV1 { decoded, decoded_pos, skip_uncompressed, .. } => {
                if *skip_uncompressed > 0 {
                    return unread.len() >= *skip_uncompressed;
                }
                if *decoded_pos < decoded.len() {
                    return true;
                }
                if let Ok((hdr, hdr_len)) = read_varint_u64(unread) {
                    let payload_len = usize::try_from(hdr >> 1).unwrap_or(usize::MAX);
                    unread.len() >= hdr_len.saturating_add(payload_len)
                } else {
                    false
                }
            }
        }
    }

    /// Reads the next wire frame. Cancel-safe: may be used directly inside `tokio::select!`.
    pub async fn next_frame(&mut self) -> io::Result<ReadFrame> {
        let mut tmp = [0u8; 16 * 1024];
        loop {
            match &mut self.mode {
                ReadMode::JsonLines { skipping, scanned } => {
                    let search_start = self.raw_pos + *scanned;
                    if let Some(rel_nl) = self.raw_buf[search_start..].iter().position(|&b| b == b'\n') {
                        let line_start = self.raw_pos;
                        let line_end = search_start + rel_nl;
                        let line_len = line_end - line_start;
                        let was_skipping = *skipping;
                        *skipping = false;
                        *scanned = 0;
                        self.raw_pos = line_end + 1;

                        let frame = if was_skipping || line_len > self.max_frame {
                            Some(ReadFrame::Oversized)
                        } else {
                            let mut line = &self.raw_buf[line_start..line_end];
                            if line.ends_with(b"\r") {
                                line = &line[..line.len() - 1];
                            }
                            if line.iter().all(u8::is_ascii_whitespace) {
                                None
                            } else {
                                Some(match serde_json::from_slice::<Value>(line) {
                                    Ok(v) => ReadFrame::Value(v),
                                    Err(e) => ReadFrame::Bad(e.to_string()),
                                })
                            }
                        };
                        self.compact_raw();
                        if let Some(frame) = frame {
                            return Ok(frame);
                        }
                        continue;
                    }
                    let unread_len = self.raw_buf.len() - self.raw_pos;
                    if unread_len > self.max_frame {
                        *skipping = true;
                        *scanned = 0;
                        self.raw_buf.clear();
                        self.raw_pos = 0;
                    } else {
                        *scanned = unread_len;
                    }
                }
                ReadMode::DeflateV1 { decomp, decoded, decoded_pos, decoder, inflate_scratch, skip_uncompressed } => {
                    if *skip_uncompressed > 0 {
                        let avail = self.raw_buf.len() - self.raw_pos;
                        if avail > 0 {
                            let take = avail.min(*skip_uncompressed);
                            self.raw_pos += take;
                            *skip_uncompressed -= take;
                            compact_buf(&mut self.raw_buf, &mut self.raw_pos);
                            if *skip_uncompressed == 0 {
                                return Ok(ReadFrame::Oversized);
                            }
                        }
                    } else {
                        if *decoded_pos < decoded.len() {
                            match decoder.decode_next(&decoded[*decoded_pos..], self.max_frame) {
                                DecodeStep::Value { value, consumed } => {
                                    *decoded_pos += consumed;
                                    compact_buf(decoded, decoded_pos);
                                    return Ok(ReadFrame::Value(value));
                                }
                                DecodeStep::Control { consumed } => {
                                    *decoded_pos += consumed;
                                    compact_buf(decoded, decoded_pos);
                                    continue;
                                }
                                DecodeStep::Oversized { consumed } => {
                                    *decoded_pos += consumed;
                                    compact_buf(decoded, decoded_pos);
                                    return Ok(ReadFrame::Oversized);
                                }
                                DecodeStep::Malformed(e) => {
                                    return Err(io::Error::new(io::ErrorKind::InvalidData, e));
                                }
                                DecodeStep::NeedMore => {}
                            }
                        }

                        let unread = &self.raw_buf[self.raw_pos..];
                        match read_varint_u64(unread) {
                            Ok((header, hdr_len)) => {
                                let compressed = (header & 1) != 0;
                                let payload_len = usize::try_from(header >> 1)
                                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "chunk length overflow"))?;
                                let decode_limit = self.max_frame.saturating_add(DECODE_HEADROOM);
                                let hard_limit = self.max_frame.saturating_add(DECODE_HEADROOM).max(HARD_MAX_INFLATE);
                                if payload_len > HARD_MAX_CHUNK {
                                    return Err(io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        format!("wire chunk {payload_len} exceeds hard limit {HARD_MAX_CHUNK}"),
                                    ));
                                }
                                if !compressed && payload_len > decode_limit {
                                    self.raw_pos += hdr_len;
                                    *skip_uncompressed = payload_len;
                                    compact_buf(&mut self.raw_buf, &mut self.raw_pos);
                                    continue;
                                }
                                if let Some(chunk_end) = hdr_len.checked_add(payload_len)
                                    && unread.len() >= chunk_end
                                {
                                    let payload_start = self.raw_pos + hdr_len;
                                    let payload_end = self.raw_pos + chunk_end;
                                    let oversized = if !compressed {
                                        let pending_decoded = decoded.len() - *decoded_pos;
                                        if pending_decoded.saturating_add(payload_len) > decode_limit {
                                            if pending_decoded == 0 {
                                                true
                                            } else {
                                                return Err(io::Error::new(
                                                    io::ErrorKind::InvalidData,
                                                    "uncompressed wire chunk exceeds decode limit",
                                                ));
                                            }
                                        } else {
                                            decoded.extend_from_slice(&self.raw_buf[payload_start..payload_end]);
                                            false
                                        }
                                    } else {
                                        matches!(
                                            inflate_chunk(
                                                decomp,
                                                &self.raw_buf[payload_start..payload_end],
                                                decoded,
                                                *decoded_pos,
                                                decode_limit,
                                                hard_limit,
                                                inflate_scratch,
                                            )?,
                                            InflateOutcome::Oversized
                                        )
                                    };
                                    self.raw_pos = payload_end;
                                    self.compact_raw();
                                    if oversized {
                                        return Ok(ReadFrame::Oversized);
                                    }
                                    continue;
                                }
                            }
                            Err(CursorErr::Eof) => {}
                            Err(CursorErr::Oversized) => return Ok(ReadFrame::Oversized),
                            Err(CursorErr::Err(e)) => {
                                return Err(io::Error::new(io::ErrorKind::InvalidData, e));
                            }
                        }
                    }
                }
            }

            let n = self.reader.read(&mut tmp).await?;
            if n == 0 {
                match &mut self.mode {
                    ReadMode::JsonLines { skipping, scanned } => {
                        let was_skipping = *skipping;
                        *skipping = false;
                        *scanned = 0;
                        if self.raw_pos < self.raw_buf.len() {
                            let line = &self.raw_buf[self.raw_pos..];
                            self.raw_pos = self.raw_buf.len();
                            let res = if was_skipping || line.len() > self.max_frame {
                                Some(ReadFrame::Oversized)
                            } else if line.iter().all(u8::is_ascii_whitespace) {
                                None
                            } else {
                                Some(match serde_json::from_slice::<Value>(line) {
                                    Ok(v) => ReadFrame::Value(v),
                                    Err(e) => ReadFrame::Bad(e.to_string()),
                                })
                            };
                            self.compact_raw();
                            if let Some(f) = res {
                                return Ok(f);
                            }
                        } else if was_skipping {
                            return Ok(ReadFrame::Oversized);
                        }
                        return Ok(ReadFrame::Eof);
                    }
                    ReadMode::DeflateV1 { decoded, decoded_pos, skip_uncompressed, .. } => {
                        if self.raw_pos < self.raw_buf.len() || *decoded_pos < decoded.len() || *skip_uncompressed > 0 {
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "truncated deflate-v1 wire stream",
                            ));
                        }
                        return Ok(ReadFrame::Eof);
                    }
                }
            }
            self.raw_buf.extend_from_slice(&tmp[..n]);
        }
    }

    fn compact_raw(&mut self) {
        compact_buf(&mut self.raw_buf, &mut self.raw_pos);
    }
}

fn compact_buf(buf: &mut Vec<u8>, pos: &mut usize) {
    if *pos == 0 {
        return;
    }
    if *pos >= buf.len() {
        buf.clear();
        *pos = 0;
    } else if *pos >= COMPACT_THRESHOLD {
        buf.drain(..*pos);
        *pos = 0;
    }
}

enum InflateOutcome {
    Ok,
    Oversized,
}

fn inflate_chunk(
    decomp: &mut Decompress,
    payload: &[u8],
    out: &mut Vec<u8>,
    out_pos: usize,
    decode_limit: usize,
    hard_limit: usize,
    scratch: &mut [u8],
) -> io::Result<InflateOutcome> {
    let orig_len = out.len();
    let mut total_produced = 0usize;
    let mut oversized = false;
    let mut push = |produced: usize, scratch: &[u8]| -> io::Result<()> {
        total_produced = total_produced.saturating_add(produced);
        if total_produced > hard_limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("decompressed wire chunk exceeds hard limit {hard_limit}"),
            ));
        }
        if !oversized {
            let buffered = (out.len() - out_pos).saturating_add(produced);
            if buffered > decode_limit {
                oversized = true;
                out.truncate(orig_len);
            } else {
                out.extend_from_slice(&scratch[..produced]);
            }
        }
        Ok(())
    };

    for slice in [payload, &SYNC_TRAILER[..]] {
        let mut off = 0;
        while off < slice.len() {
            let before_in = decomp.total_in();
            let before_out = decomp.total_out();
            let status = decomp
                .decompress(&slice[off..], scratch, FlushDecompress::Sync)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("wire inflate error: {e}")))?;
            let consumed = (decomp.total_in() - before_in) as usize;
            let produced = (decomp.total_out() - before_out) as usize;
            off += consumed;
            if produced > 0 {
                push(produced, scratch)?;
            }
            if consumed == 0 && produced == 0 {
                if matches!(status, flate2::Status::StreamEnd) {
                    break;
                }
                return Err(io::Error::new(io::ErrorKind::InvalidData, "wire inflate stalled"));
            }
        }
    }
    loop {
        let before_out = decomp.total_out();
        let _ = decomp
            .decompress(&[], scratch, FlushDecompress::Sync)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("wire inflate flush error: {e}")))?;
        let produced = (decomp.total_out() - before_out) as usize;
        if produced == 0 {
            break;
        }
        push(produced, scratch)?;
    }
    Ok(if oversized { InflateOutcome::Oversized } else { InflateOutcome::Ok })
}

enum PendingDelta {
    Text(String),
    Thinking(String),
    ToolCallDelta { id: String, json: String },
    ToolOutput { id: String, chunk: String },
}

enum WriteMode {
    JsonLines {
        pending: Vec<u8>,
    },
    DeflateV1 {
        comp: Box<Compress>,
        encoder: Box<EncoderState>,
        coalesce: Option<PendingDelta>,
        pending_compress: Vec<u8>,
        frame_tmp: Vec<u8>,
        comp_tmp: Vec<u8>,
        scratch: Vec<u8>,
        out_wire: Vec<u8>,
    },
}

/// Async wire writer supporting plain JSON lines and `deflate-v1` with streaming delta coalescing.
pub struct WireWriter<W> {
    writer: W,
    mode: WriteMode,
    broken: bool,
    pending_err: Option<io::Error>,
}

impl<W: AsyncWrite + Unpin> WireWriter<W> {
    pub fn new(writer: W) -> Self {
        Self { writer, mode: WriteMode::JsonLines { pending: Vec::new() }, broken: false, pending_err: None }
    }

    /// Switches to `deflate-v1`. Must be called after flushing the plain JSON `Hello` line.
    pub fn enable_deflate_v1(&mut self) {
        let mut comp = Box::new(Compress::new(Compression::new(DEFLATE_LEVEL), false));
        comp.set_dictionary(WIRE_DICT).expect("WIRE_DICT fits within raw deflate window");
        self.mode = WriteMode::DeflateV1 {
            comp,
            encoder: Box::new(EncoderState::new()),
            coalesce: None,
            pending_compress: Vec::with_capacity(8192),
            frame_tmp: Vec::with_capacity(4096),
            comp_tmp: Vec::with_capacity(8192),
            scratch: vec![0u8; 32 * 1024],
            out_wire: Vec::with_capacity(8192),
        };
    }

    pub fn is_compressed(&self) -> bool {
        matches!(self.mode, WriteMode::DeflateV1 { .. })
    }

    /// Bytes currently queued (before compression) waiting for `flush()`.
    pub fn pending_bytes(&self) -> usize {
        match &self.mode {
            WriteMode::JsonLines { pending } => pending.len(),
            WriteMode::DeflateV1 { coalesce, pending_compress, out_wire, .. } => {
                let c = match coalesce {
                    Some(PendingDelta::Text(s) | PendingDelta::Thinking(s)) => s.len(),
                    Some(PendingDelta::ToolCallDelta { json: s, .. } | PendingDelta::ToolOutput { chunk: s, .. }) => {
                        s.len()
                    }
                    None => 0,
                };
                c + pending_compress.len() + out_wire.len()
            }
        }
    }

    /// Queues one pre-serialized JSON wire line into the outbound batch.
    pub fn queue_json(&mut self, line: &str) {
        if self.broken || self.pending_err.is_some() {
            return;
        }
        match &mut self.mode {
            WriteMode::JsonLines { pending } => {
                pending.extend_from_slice(line.as_bytes());
                pending.push(b'\n');
            }
            WriteMode::DeflateV1 {
                comp,
                encoder,
                coalesce,
                pending_compress,
                frame_tmp,
                comp_tmp,
                scratch,
                out_wire,
            } => {
                if let Some(delta) = parse_streaming_delta(line) {
                    if let Some(cur) = coalesce.as_mut()
                        && merge_delta(cur, &delta)
                    {
                        return;
                    }
                    if let Some(prev) = coalesce.replace(delta) {
                        encode_pending_delta(prev, encoder, pending_compress);
                        if pending_compress.len() >= CHUNK_FLUSH_BYTES
                            && let Err(e) = flush_pending_to_wire(comp, pending_compress, comp_tmp, scratch, out_wire)
                        {
                            self.pending_err = Some(e);
                        }
                    }
                    return;
                }
                if let Some(prev) = coalesce.take() {
                    encode_pending_delta(prev, encoder, pending_compress);
                }
                // Keep any TAG_RESET_IDS in the normal stream ahead of large/uncompressed chunks.
                encoder.maybe_reset_ids(pending_compress);
                frame_tmp.clear();
                let hint = encoder.encode_json(line, frame_tmp);
                if hint.bypass_compress {
                    if let Err(e) = flush_pending_to_wire(comp, pending_compress, comp_tmp, scratch, out_wire) {
                        self.pending_err = Some(e);
                        return;
                    }
                    push_varint(out_wire, frame_tmp.len() << 1);
                    out_wire.extend_from_slice(frame_tmp);
                } else if frame_tmp.len() >= CHUNK_FLUSH_BYTES {
                    // Isolate large frames in their own outer chunk so a size-limited reader can skip them cleanly.
                    if let Err(e) = flush_pending_to_wire(comp, pending_compress, comp_tmp, scratch, out_wire) {
                        self.pending_err = Some(e);
                        return;
                    }
                    pending_compress.extend_from_slice(frame_tmp);
                    if let Err(e) = flush_pending_to_wire(comp, pending_compress, comp_tmp, scratch, out_wire) {
                        self.pending_err = Some(e);
                    }
                } else {
                    pending_compress.extend_from_slice(frame_tmp);
                    if pending_compress.len() >= CHUNK_FLUSH_BYTES
                        && let Err(e) = flush_pending_to_wire(comp, pending_compress, comp_tmp, scratch, out_wire)
                    {
                        self.pending_err = Some(e);
                    }
                }
            }
        }
    }

    /// Compresses (when in `deflate-v1`) and writes all queued lines to the underlying stream.
    pub async fn flush(&mut self) -> io::Result<()> {
        if self.broken {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "wire writer stream is broken"));
        }
        if let Some(e) = self.pending_err.take() {
            self.broken = true;
            return Err(e);
        }
        let res = match &mut self.mode {
            WriteMode::JsonLines { pending } => {
                let r = if !pending.is_empty() {
                    let r = self.writer.write_all(pending).await;
                    pending.clear();
                    r
                } else {
                    Ok(())
                };
                match r {
                    Ok(()) => self.writer.flush().await,
                    Err(e) => Err(e),
                }
            }
            WriteMode::DeflateV1 { comp, encoder, coalesce, pending_compress, comp_tmp, scratch, out_wire, .. } => {
                if let Some(prev) = coalesce.take() {
                    encode_pending_delta(prev, encoder, pending_compress);
                }
                if let Err(e) = flush_pending_to_wire(comp, pending_compress, comp_tmp, scratch, out_wire) {
                    out_wire.clear();
                    self.broken = true;
                    return Err(e);
                }
                let r = if !out_wire.is_empty() {
                    let r = self.writer.write_all(out_wire).await;
                    out_wire.clear();
                    r
                } else {
                    Ok(())
                };
                match r {
                    Ok(()) => self.writer.flush().await,
                    Err(e) => Err(e),
                }
            }
        };
        if let Err(e) = res {
            self.broken = true;
            return Err(e);
        }
        Ok(())
    }

    /// Queues one JSON wire line and flushes immediately.
    pub async fn send_json(&mut self, line: &str) -> io::Result<()> {
        self.queue_json(line);
        self.flush().await
    }

    /// Sends a serialized JSON wire line that may carry a secret without copying it into
    /// reusable buffers or deflate compression history.
    pub async fn send_sensitive_json(&mut self, line: &str) -> io::Result<()> {
        self.flush().await?;
        let res = match &self.mode {
            WriteMode::JsonLines { .. } => {
                let mut frame = Zeroizing::new(Vec::with_capacity(line.len() + 1));
                frame.extend_from_slice(line.as_bytes());
                frame.push(b'\n');
                self.writer.write_all(&frame).await
            }
            WriteMode::DeflateV1 { .. } => {
                let mut inner = Zeroizing::new(Vec::with_capacity(1 + 10 + line.len()));
                inner.push(TAG_JSON);
                push_varint(&mut inner, line.len());
                inner.extend_from_slice(line.as_bytes());
                let mut outer = Zeroizing::new(Vec::with_capacity(10 + inner.len()));
                push_varint(&mut outer, inner.len() << 1);
                outer.extend_from_slice(&inner);
                self.writer.write_all(&outer).await
            }
        };
        if let Err(e) = res {
            self.broken = true;
            return Err(e);
        }
        if let Err(e) = self.writer.flush().await {
            self.broken = true;
            return Err(e);
        }
        Ok(())
    }

    /// Serializes and sends one wire message immediately.
    pub async fn send_line<T: Serialize>(&mut self, msg: &T) -> io::Result<()> {
        let line = to_line(msg);
        self.send_json(&line).await
    }

    /// Serializes and sends a `ClientLine`, zeroizing and bypassing compression history for secrets.
    pub async fn send_client_line(&mut self, line: &ClientLine) -> io::Result<()> {
        if is_sensitive_client_line(line) {
            let text = Zeroizing::new(to_line(line));
            self.send_sensitive_json(&text).await
        } else {
            self.send_line(line).await
        }
    }

    /// Flushes any remaining queued data (unless the stream already failed) and shuts down the write half.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        if !self.broken {
            let _ = self.flush().await;
        }
        self.writer.shutdown().await
    }
}

fn parse_streaming_delta(line: &str) -> Option<PendingDelta> {
    if !super::codec::is_coalesceable_json(line) {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    let ev = v.get("event")?.get("Event")?.as_object()?;
    if ev.len() != 1 {
        return None;
    }
    let (k, body) = ev.iter().next()?;
    match k.as_str() {
        "Text" => Some(PendingDelta::Text(body.as_str()?.to_owned())),
        "Thinking" => Some(PendingDelta::Thinking(body.as_str()?.to_owned())),
        "ToolCallDelta" => {
            let m = body.as_object()?;
            if m.len() != 2 {
                return None;
            }
            Some(PendingDelta::ToolCallDelta {
                id: m.get("id")?.as_str()?.to_owned(),
                json: m.get("json")?.as_str()?.to_owned(),
            })
        }
        "ToolOutput" => {
            let m = body.as_object()?;
            if m.len() != 2 {
                return None;
            }
            Some(PendingDelta::ToolOutput {
                id: m.get("id")?.as_str()?.to_owned(),
                chunk: m.get("chunk")?.as_str()?.to_owned(),
            })
        }
        _ => None,
    }
}

fn merge_delta(cur: &mut PendingDelta, next: &PendingDelta) -> bool {
    match (cur, next) {
        (PendingDelta::Text(a), PendingDelta::Text(b)) => {
            a.push_str(b);
            true
        }
        (PendingDelta::Thinking(a), PendingDelta::Thinking(b)) => {
            a.push_str(b);
            true
        }
        (PendingDelta::ToolCallDelta { id: a, json: aj }, PendingDelta::ToolCallDelta { id: b, json: bj })
            if a == b =>
        {
            aj.push_str(bj);
            true
        }
        (PendingDelta::ToolOutput { id: a, chunk: ac }, PendingDelta::ToolOutput { id: b, chunk: bc }) if a == b => {
            ac.push_str(bc);
            true
        }
        _ => false,
    }
}

fn encode_pending_delta(delta: PendingDelta, encoder: &mut EncoderState, out: &mut Vec<u8>) {
    let v = match delta {
        PendingDelta::Text(s) => serde_json::json!({"event": {"Event": {"Text": s}}}),
        PendingDelta::Thinking(s) => serde_json::json!({"event": {"Event": {"Thinking": s}}}),
        PendingDelta::ToolCallDelta { id, json } => {
            serde_json::json!({"event": {"Event": {"ToolCallDelta": {"id": id, "json": json}}}})
        }
        PendingDelta::ToolOutput { id, chunk } => {
            serde_json::json!({"event": {"Event": {"ToolOutput": {"id": id, "chunk": chunk}}}})
        }
    };
    let _ = encoder.encode_value(&v, None, out);
}

fn flush_pending_to_wire(
    comp: &mut Compress,
    pending: &mut Vec<u8>,
    comp_tmp: &mut Vec<u8>,
    scratch: &mut [u8],
    out_wire: &mut Vec<u8>,
) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    comp_tmp.clear();
    let mut off = 0;
    while off < pending.len() {
        let before_in = comp.total_in();
        let before_out = comp.total_out();
        comp.compress(&pending[off..], scratch, FlushCompress::None)
            .map_err(|e| io::Error::other(format!("wire compress error: {e}")))?;
        let consumed = (comp.total_in() - before_in) as usize;
        let produced = (comp.total_out() - before_out) as usize;
        off += consumed;
        comp_tmp.extend_from_slice(&scratch[..produced]);
        if consumed == 0 && produced == 0 {
            pending.clear();
            return Err(io::Error::other("wire compress stalled"));
        }
    }
    loop {
        let before_out = comp.total_out();
        comp.compress(&[], scratch, FlushCompress::Sync)
            .map_err(|e| io::Error::other(format!("wire compress flush error: {e}")))?;
        let produced = (comp.total_out() - before_out) as usize;
        comp_tmp.extend_from_slice(&scratch[..produced]);
        if produced < scratch.len() {
            break;
        }
    }
    pending.clear();
    let Some(payload) = comp_tmp.strip_suffix(&SYNC_TRAILER) else {
        return Err(io::Error::other("wire compress missing RFC 7692 sync trailer"));
    };
    push_varint(out_wire, (payload.len() << 1) | 1);
    out_wire.extend_from_slice(payload);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{
        AgentEvent, CacheStatus, GitInfo, JobKind, ProviderUsage, QuotaWindow, StatusSnapshot, SubagentState,
        SubagentStatus, Timing,
    };
    use crate::message::Image;
    use crate::permissions::PermissionMode;
    use crate::prlink::GithubRepo;
    use crate::tool::{BashMeta, FileChange, FileMeta, ToolMeta, ToolOutput};
    use crate::wire::{AgentAdapter, AgentLine, CODEC_V1, ClientLine, MIN_WIRE, WIRE, WireEvent, strip_hello_codec};
    use base64::Engine as _;
    use serde_json::json;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use std::time::{Duration, UNIX_EPOCH};
    use tokio::io::ReadBuf;

    struct CountingWrite<W> {
        inner: W,
        bytes: Arc<AtomicUsize>,
    }

    impl<W: AsyncWrite + Unpin> AsyncWrite for CountingWrite<W> {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            let p = Pin::new(&mut self.inner).poll_write(cx, buf);
            if let Poll::Ready(Ok(n)) = p {
                self.bytes.fetch_add(n, Ordering::Relaxed);
            }
            p
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_flush(cx)
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    struct DripRead<R> {
        inner: R,
        max_chunk: usize,
    }

    impl<R: AsyncRead + Unpin> AsyncRead for DripRead<R> {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            let cap = buf.remaining().min(self.max_chunk);
            let mut sub = vec![0u8; cap];
            let mut sub_buf = ReadBuf::new(&mut sub);
            match Pin::new(&mut self.inner).poll_read(cx, &mut sub_buf) {
                Poll::Ready(Ok(())) => {
                    buf.put_slice(sub_buf.filled());
                    Poll::Ready(Ok(()))
                }
                other => other,
            }
        }
    }

    fn png_b64(len: usize) -> String {
        let mut raw = vec![0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        while raw.len() < len {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            raw.push((x & 0xff) as u8);
        }
        base64::engine::general_purpose::STANDARD.encode(&raw)
    }

    #[tokio::test]
    async fn deflate_v1_roundtrips_all_frame_types_deltas_images_and_id_table_resets() {
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let mut writer = WireWriter::new(server_io);
        let mut reader = WireReader::new(DripRead { inner: client_io, max_chunk: 7 }, 4 * 1024 * 1024);

        let hello = AgentLine::Hello {
            wire: WIRE,
            min_wire: Some(MIN_WIRE),
            version: "test".into(),
            host: json!({"cwd": "/work"}),
            codec: Some(CODEC_V1.into()),
        };

        let mut msgs: Vec<Value> = Vec::new();
        let push_ev = |msgs: &mut Vec<Value>, e: AgentEvent| {
            msgs.push(serde_json::to_value(AgentLine::Event(WireEvent::Event(e))).unwrap());
        };

        push_ev(&mut msgs, AgentEvent::Thinking("step 1\n".into()));
        push_ev(&mut msgs, AgentEvent::BlockEnd);
        // ToolCallDelta -> ToolStart dedup
        push_ev(&mut msgs, AgentEvent::ToolCallDelta { id: "c1".into(), json: r#"{"command":"#.into() });
        push_ev(&mut msgs, AgentEvent::ToolCallDelta { id: "c1".into(), json: r#""echo hi"}"#.into() });
        push_ev(
            &mut msgs,
            AgentEvent::ToolStart {
                id: "c1".into(),
                name: "bash".into(),
                args: json!({"command": "echo hi"}),
                builtin: true,
            },
        );
        // ToolOutput -> ToolEnd prefix dedup + metadata-only image + inline binary image
        push_ev(&mut msgs, AgentEvent::ToolOutput { id: "c1".into(), chunk: "line1\n".into() });
        push_ev(&mut msgs, AgentEvent::ToolOutput { id: "c1".into(), chunk: "line2\n".into() });
        push_ev(
            &mut msgs,
            AgentEvent::ToolEnd {
                id: "c1".into(),
                name: "bash".into(),
                output: ToolOutput {
                    text: "line1\nline2\nWall time: 0.1s".into(),
                    is_error: false,
                    display: Some("--- a/f\n+++ b/f\n-x\n+y\n".into()),
                    details: Some(json!({"extra": 1})),
                    meta: Some(ToolMeta::Bash(BashMeta { output_end: 12, exit_code: Some(0), ..Default::default() })),
                    images: vec![
                        Image { mime_type: "image/png".into(), data: String::new(), bytes: 1024, blob: "b1".into() },
                        Image { mime_type: "image/png".into(), data: png_b64(4096), bytes: 4096, blob: "b2".into() },
                    ],
                    changes: vec![],
                },
            },
        );
        // Status delta (initial + modified + unchanged)
        let mut st = StatusSnapshot { model_id: "p/m".into(), tokens_out: 10, cost: 0.01, ..Default::default() };
        push_ev(&mut msgs, AgentEvent::Status(st.clone()));
        st.tokens_out = 42;
        st.cost = 0.05;
        push_ev(&mut msgs, AgentEvent::Status(st.clone()));
        push_ev(&mut msgs, AgentEvent::Status(st));
        // Jobs delta + length change
        let started = UNIX_EPOCH + Duration::from_secs(1000);
        let mut job = SubagentStatus {
            name: "j1".into(),
            agent: "task".into(),
            tools: 1,
            last: "read".into(),
            state: SubagentState::Running,
            kind: JobKind::Subagent,
            cwd: PathBuf::from("/w"),
            task: "work".into(),
            started,
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: vec![],
            call: None,
            result_line: None,
        };
        push_ev(&mut msgs, AgentEvent::Jobs(vec![job.clone()]));
        job.tools = 2;
        job.last = "bash".into();
        push_ev(&mut msgs, AgentEvent::Jobs(vec![job.clone()]));
        push_ev(&mut msgs, AgentEvent::Jobs(vec![job.clone(), job]));
        // JobOutput append + rolling-window prefix drop + full reset
        let base_tail = (0..10).map(|i| format!("output-line-{i:02}: compilation step ok\n")).collect::<String>();
        let appended = format!("{base_tail}output-line-10: more output\n");
        let shifted = format!("{}output-line-11: shifted window\n", &appended[64..]);
        push_ev(&mut msgs, AgentEvent::JobOutput { id: "bg".into(), tail: base_tail });
        push_ev(&mut msgs, AgentEvent::JobOutput { id: "bg".into(), tail: appended });
        push_ev(&mut msgs, AgentEvent::JobOutput { id: "bg".into(), tail: shifted });
        push_ev(&mut msgs, AgentEvent::JobOutput { id: "bg".into(), tail: "completely different".into() });
        // HostReply raw UTF-8 + binary data_b64
        msgs.push(
            serde_json::to_value(AgentLine::HostReply { id: 1, result: Ok(json!({"diff": "+line\n".repeat(40)})) })
                .unwrap(),
        );
        msgs.push(
            serde_json::to_value(AgentLine::HostReply {
                id: 2,
                result: Ok(json!({"size": 4096, "data_b64": png_b64(4096)})),
            })
            .unwrap(),
        );
        // Exercise ID table reset past 256 distinct IDs
        for i in 0..270 {
            push_ev(&mut msgs, AgentEvent::ToolOutput { id: format!("call_{i}"), chunk: "x".into() });
        }

        let send_msgs = msgs.clone();
        let sender = tokio::spawn(async move {
            writer.send_line(&hello).await.unwrap();
            writer.enable_deflate_v1();
            for m in &send_msgs {
                writer.send_json(&m.to_string()).await.unwrap();
            }
            writer.shutdown().await.unwrap();
        });

        let ReadFrame::Value(h) = reader.next_frame().await.unwrap() else { panic!("no hello") };
        assert_eq!(h["hello"]["codec"], json!(CODEC_V1));
        reader.enable_deflate_v1(Direction::AgentToClient);
        let mut got = Vec::new();
        while let ReadFrame::Value(v) = reader.next_frame().await.unwrap() {
            got.push(v);
        }
        sender.await.unwrap();
        assert_eq!(got.len(), msgs.len());
        for (i, (g, e)) in got.iter().zip(&msgs).enumerate() {
            assert_eq!(g, e, "mismatch at frame {i}");
        }

        // ClientToAgent binary host call roundtrip.
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let mut cw = WireWriter::new(client_io);
        cw.enable_deflate_v1();
        let call = ClientLine::Host {
            id: 3,
            call: "write_bytes".into(),
            args: json!({"path": "/tmp/a.png", "data_b64": png_b64(2048)}),
        };
        let expected_call = serde_json::to_value(&call).unwrap();
        cw.send_client_line(&call).await.unwrap();
        cw.shutdown().await.unwrap();
        let mut sr = WireReader::new(server_io, 4 * 1024 * 1024);
        sr.enable_deflate_v1(Direction::ClientToAgent);
        let ReadFrame::Value(got_call) = sr.next_frame().await.unwrap() else { panic!("no call") };
        assert_eq!(got_call, expected_call);
    }

    #[tokio::test]
    async fn tool_end_image_uses_raw_binary_and_fallback_clears_stream_tracker() {
        // 1. Verify ToolEnd with real camelCase Image (`mimeType`) takes the raw-binary path (smaller than base64 JSON).
        let img = Image { mime_type: "image/png".into(), data: png_b64(8192), bytes: 8192, blob: "b2".into() };
        let ev = AgentLine::Event(WireEvent::Event(AgentEvent::ToolEnd {
            id: "img1".into(),
            name: "read".into(),
            output: ToolOutput {
                text: "Read image".into(),
                is_error: false,
                display: None,
                details: None,
                meta: None,
                images: vec![img],
                changes: vec![],
            },
        }));
        let plain_json = to_line(&ev);
        let (c, s) = tokio::io::duplex(64 * 1024);
        let counted = Arc::new(AtomicUsize::new(0));
        let mut w = WireWriter::new(CountingWrite { inner: s, bytes: counted.clone() });
        w.enable_deflate_v1();
        w.send_json(&plain_json).await.unwrap();
        w.shutdown().await.unwrap();
        let wire_bytes = counted.load(Ordering::Relaxed);
        assert!(
            wire_bytes < 8192 + 256,
            "expected raw binary image bypass (< 8448 B), got {wire_bytes} B vs plain {} B",
            plain_json.len()
        );
        let mut r = WireReader::new(c, 4 * 1024 * 1024);
        r.enable_deflate_v1(Direction::AgentToClient);
        let ReadFrame::Value(got) = r.next_frame().await.unwrap() else { panic!("no image frame") };
        assert_eq!(got, serde_json::from_str::<Value>(&plain_json).unwrap());

        // 2. Fallback ToolEnd (non-empty `changes`) must clear streamed_out on both ends so reusing the ID stays lossless.
        let (c, s) = tokio::io::duplex(64 * 1024);
        let mut w = WireWriter::new(s);
        w.enable_deflate_v1();
        let mut expected = Vec::new();
        for ev in [
            AgentEvent::ToolOutput { id: "reuse".into(), chunk: "first-out\n".into() },
            AgentEvent::ToolEnd {
                id: "reuse".into(),
                name: "edit".into(),
                output: ToolOutput {
                    text: "first-out\ndone".into(),
                    is_error: false,
                    display: None,
                    details: None,
                    meta: None,
                    images: vec![],
                    changes: vec![FileChange {
                        path: PathBuf::from("/f"),
                        old: Some("a".into()),
                        new: Some("b".into()),
                    }],
                },
            },
            AgentEvent::ToolOutput { id: "reuse".into(), chunk: "second-out\n".into() },
            AgentEvent::ToolEnd {
                id: "reuse".into(),
                name: "bash".into(),
                output: ToolOutput {
                    text: "second-out\nok".into(),
                    is_error: false,
                    display: None,
                    details: None,
                    meta: None,
                    images: vec![],
                    changes: vec![],
                },
            },
        ] {
            let line = AgentLine::Event(WireEvent::Event(ev));
            expected.push(serde_json::to_value(&line).unwrap());
            w.send_line(&line).await.unwrap();
        }
        w.shutdown().await.unwrap();
        let mut r = WireReader::new(c, 4 * 1024 * 1024);
        r.enable_deflate_v1(Direction::AgentToClient);
        for exp in expected {
            let ReadFrame::Value(got) = r.next_frame().await.unwrap() else { panic!("expected value") };
            assert_eq!(got, exp);
        }
    }

    #[tokio::test]
    async fn deflate_v1_handles_pipelined_hello_in_one_read_and_cancel_safe_select() {
        // 1. Single-read pipelined hello: raw_buf holds compressed bytes immediately after `\n`.
        let mut wire_bytes = Vec::new();
        {
            let mut writer = WireWriter::new(&mut wire_bytes);
            let hello = AgentLine::Hello {
                wire: WIRE,
                min_wire: Some(MIN_WIRE),
                version: "test".into(),
                host: json!({}),
                codec: Some(CODEC_V1.into()),
            };
            writer.send_line(&hello).await.unwrap();
            writer.enable_deflate_v1();
            for i in 0..5 {
                writer
                    .send_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Text(format!("pipe-{i} ")))))
                    .await
                    .unwrap();
            }
            writer.shutdown().await.unwrap();
        }
        let mut reader = WireReader::new(std::io::Cursor::new(wire_bytes), 1024 * 1024);
        let ReadFrame::Value(h) = reader.next_frame().await.unwrap() else { panic!("no hello") };
        assert_eq!(h["hello"]["codec"], json!(CODEC_V1));
        reader.enable_deflate_v1(Direction::AgentToClient);
        assert!(reader.has_buffered(), "compressed bytes past hello newline must remain buffered");
        let mut piped = String::new();
        while let ReadFrame::Value(v) = reader.next_frame().await.unwrap() {
            piped.push_str(v["event"]["Event"]["Text"].as_str().unwrap());
        }
        assert_eq!(piped, "pipe-0 pipe-1 pipe-2 pipe-3 pipe-4 ");

        // 2. 1-byte drip + repeated tokio::select! cancellation proves cancel-safety and atomic NeedMore.
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let mut writer = WireWriter::new(server_io);
        let hello = AgentLine::Hello {
            wire: WIRE,
            min_wire: Some(MIN_WIRE),
            version: "test".into(),
            host: json!({}),
            codec: Some(CODEC_V1.into()),
        };
        writer.send_line(&hello).await.unwrap();
        writer.enable_deflate_v1();
        for i in 0..10 {
            writer.send_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Text(format!("tok-{i} "))))).await.unwrap();
        }
        writer.shutdown().await.unwrap();

        let mut reader = WireReader::new(DripRead { inner: client_io, max_chunk: 1 }, 1024 * 1024);
        let ReadFrame::Value(h) = reader.next_frame().await.unwrap() else { panic!("no hello") };
        assert_eq!(h["hello"]["codec"], json!(CODEC_V1));
        reader.enable_deflate_v1(Direction::AgentToClient);

        let mut texts = Vec::new();
        let mut tick = tokio::time::interval(Duration::from_micros(50));
        loop {
            tokio::select! {
                biased;
                _ = tick.tick() => {}
                frame = reader.next_frame() => match frame.unwrap() {
                    ReadFrame::Value(v) => texts.push(v["event"]["Event"]["Text"].as_str().unwrap().to_owned()),
                    ReadFrame::Eof => break,
                    other => panic!("unexpected frame: {:?}", matches!(other, ReadFrame::Bad(_))),
                }
            }
        }
        assert_eq!(texts.len(), 10);
        assert_eq!(texts.concat(), (0..10).map(|i| format!("tok-{i} ")).collect::<String>());
    }

    #[tokio::test]
    async fn oversized_compressed_and_uncompressed_frames_recover_without_disconnect() {
        let (c, s) = tokio::io::duplex(512 * 1024);
        let mut w = WireWriter::new(s);
        w.enable_deflate_v1();

        let small = |label: &str| AgentLine::Event(WireEvent::Event(AgentEvent::Text(label.into())));
        let big_prompt = |len: usize| {
            AgentLine::Event(WireEvent::Event(AgentEvent::UserPrompt {
                text: "a".repeat(len),
                images: vec![],
                command: None,
            }))
        };
        let big_png = AgentLine::Event(WireEvent::Event(AgentEvent::ToolEnd {
            id: "png1".into(),
            name: "read".into(),
            output: ToolOutput {
                text: "img".into(),
                is_error: false,
                display: None,
                details: None,
                meta: None,
                images: vec![Image {
                    mime_type: "image/png".into(),
                    data: png_b64(120 * 1024),
                    bytes: 120 * 1024,
                    blob: "b".into(),
                }],
                changes: vec![],
            },
        }));

        let sender = tokio::spawn(async move {
            w.send_line(&small("before-all")).await.unwrap();
            // 1. Compressed frame well above decode_limit (32 KiB + 64 KiB = 96 KiB).
            w.send_line(&big_prompt(140 * 1024)).await.unwrap();
            w.send_line(&small("after-big-compressed")).await.unwrap();
            // 2. Uncompressed binary PNG above decode_limit (streaming skip_uncompressed).
            w.send_line(&big_png).await.unwrap();
            w.send_line(&small("after-big-uncompressed")).await.unwrap();
            // 3. Boundary compressed frame between max_frame (32 KiB) and decode_limit (96 KiB).
            w.send_line(&big_prompt(40 * 1024)).await.unwrap();
            w.send_line(&small("after-boundary")).await.unwrap();
            w.shutdown().await.unwrap();
        });

        let mut r = WireReader::new(DripRead { inner: c, max_chunk: 512 }, 32 * 1024);
        r.enable_deflate_v1(Direction::AgentToClient);
        let ReadFrame::Value(v1) = r.next_frame().await.unwrap() else { panic!("expected v1") };
        assert_eq!(v1["event"]["Event"]["Text"], json!("before-all"));
        assert!(matches!(r.next_frame().await.unwrap(), ReadFrame::Oversized));
        let ReadFrame::Value(v2) = r.next_frame().await.unwrap() else { panic!("expected v2") };
        assert_eq!(v2["event"]["Event"]["Text"], json!("after-big-compressed"));
        assert!(matches!(r.next_frame().await.unwrap(), ReadFrame::Oversized));
        let ReadFrame::Value(v3) = r.next_frame().await.unwrap() else { panic!("expected v3") };
        assert_eq!(v3["event"]["Event"]["Text"], json!("after-big-uncompressed"));
        assert!(matches!(r.next_frame().await.unwrap(), ReadFrame::Oversized));
        let ReadFrame::Value(v4) = r.next_frame().await.unwrap() else { panic!("expected v4") };
        assert_eq!(v4["event"]["Event"]["Text"], json!("after-boundary"));
        assert!(matches!(r.next_frame().await.unwrap(), ReadFrame::Eof));
        sender.await.unwrap();
    }

    #[tokio::test]
    async fn sensitive_client_lines_bypass_deflate_history_and_roundtrip() {
        let mut raw = Vec::new();
        let secret_approve = ClientLine::Command(crate::wire::WireCommand::Approval {
            id: 7,
            decision: crate::permissions::ApprovalDecision::Allow {
                scope: crate::permissions::ApprovalScope::Once,
                note: None,
                patterns: None,
                model: None,
                secret: Some(mu_common::secret::Secret::new("super-secret-token".into())),
            },
        });
        let save_key =
            ClientLine::Host { id: 8, call: "save_key".into(), args: json!({"id": "openai", "key": "sk-secret"}) };
        let detach = ClientLine::Detach;
        {
            let mut w = WireWriter::new(&mut raw);
            w.enable_deflate_v1();
            w.send_client_line(&secret_approve).await.unwrap();
            w.send_client_line(&save_key).await.unwrap();
            w.send_client_line(&detach).await.unwrap();
            w.shutdown().await.unwrap();
        }
        // First outer chunk header must have compressed bit = 0 (uncompressed TAG_JSON bypass).
        let (hdr, _) = read_varint_u64(&raw).unwrap();
        assert_eq!(hdr & 1, 0, "sensitive client line must bypass deflate compression");

        let mut r = WireReader::new(std::io::Cursor::new(raw), 1024 * 1024);
        r.enable_deflate_v1(Direction::ClientToAgent);
        let ReadFrame::Value(v1) = r.next_frame().await.unwrap() else { panic!("v1") };
        assert_eq!(v1, serde_json::to_value(&secret_approve).unwrap());
        let ReadFrame::Value(v2) = r.next_frame().await.unwrap() else { panic!("v2") };
        assert_eq!(v2, serde_json::to_value(&save_key).unwrap());
        let ReadFrame::Value(v3) = r.next_frame().await.unwrap() else { panic!("v3") };
        assert_eq!(v3, serde_json::to_value(&detach).unwrap());
        assert!(matches!(r.next_frame().await.unwrap(), ReadFrame::Eof));
    }

    #[tokio::test]
    async fn malformed_direction_varint_index_bounds_and_truncated_eof_are_rejected() {
        // JsonLines oversized line is skipped cleanly and the next valid line still arrives.
        let (c, mut s) = tokio::io::duplex(4096);
        s.write_all(format!("{{\"a\":\"{}\"}}\n{{\"ok\":true}}\n", "x".repeat(200)).as_bytes()).await.unwrap();
        s.shutdown().await.unwrap();
        let mut r = WireReader::new(c, 64);
        assert!(matches!(r.next_frame().await.unwrap(), ReadFrame::Oversized));
        let ReadFrame::Value(v) = r.next_frame().await.unwrap() else { panic!("expected second line") };
        assert_eq!(v, json!({"ok": true}));

        // DeflateV1 corrupt payload returns InvalidData.
        let mut bad = Vec::new();
        push_varint(&mut bad, (8 << 1) | 1);
        bad.extend_from_slice(&[0xff, 0x00, 0xde, 0xad, 0xbe, 0xef, 0x11, 0x22]);
        let mut r = WireReader::new(std::io::Cursor::new(bad), 4096);
        r.enable_deflate_v1(Direction::AgentToClient);
        assert_eq!(r.next_frame().await.unwrap_err().kind(), io::ErrorKind::InvalidData);

        // ClientToAgent rejects agent-only stateful tag (TAG_TEXT = 0x01).
        let mut inner = vec![0x01, 2, b'h', b'i'];
        let mut outer = Vec::new();
        push_varint(&mut outer, inner.len() << 1);
        outer.append(&mut inner);
        let mut r = WireReader::new(std::io::Cursor::new(outer), 4096);
        r.enable_deflate_v1(Direction::ClientToAgent);
        assert_eq!(r.next_frame().await.unwrap_err().kind(), io::ErrorKind::InvalidData);

        // Varint overflow on 10th byte (> 1) is rejected.
        let overflow_varint = vec![0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02];
        assert!(matches!(read_varint_u64(&overflow_varint), Err(CursorErr::Err(_))));

        // Tool index >= MAX_INTERNED_IDS (e.g. 65536) is rejected instead of aliasing to 0.
        let mut bad_idx = vec![0x04]; // TAG_TOOL_CALL_DELTA_NEW
        push_varint(&mut bad_idx, 65536);
        push_varint(&mut bad_idx, 2);
        bad_idx.extend_from_slice(b"id");
        push_varint(&mut bad_idx, 2);
        bad_idx.extend_from_slice(b"{}");
        let mut outer = Vec::new();
        push_varint(&mut outer, bad_idx.len() << 1);
        outer.extend_from_slice(&bad_idx);
        let mut r = WireReader::new(std::io::Cursor::new(outer), 4096);
        r.enable_deflate_v1(Direction::AgentToClient);
        assert_eq!(r.next_frame().await.unwrap_err().kind(), io::ErrorKind::InvalidData);

        // Truncated outer chunk at EOF returns UnexpectedEof, not silent Eof.
        let mut trunc = Vec::new();
        push_varint(&mut trunc, 20 << 1);
        trunc.extend_from_slice(b"short");
        let mut r = WireReader::new(std::io::Cursor::new(trunc), 4096);
        r.enable_deflate_v1(Direction::AgentToClient);
        assert_eq!(r.next_frame().await.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn strip_hello_codec_removes_codec_only_from_hello() {
        let hello = r#"{"hello":{"wire":54,"version":"x","codec":"deflate-v1"}}"#.to_owned();
        let stripped = strip_hello_codec(hello);
        assert!(!stripped.contains("codec"), "{stripped}");
        assert!(stripped.contains(r#""wire":54"#), "{stripped}");
        let other = r#"{"detach":null}"#.to_owned();
        assert_eq!(strip_hello_codec(other.clone()), other);
    }

    #[tokio::test]
    async fn deflate_v1_reduces_realistic_wire_traffic_by_at_least_80_percent() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf();
        let read_slice = |rel: &str, len: usize| {
            let s = std::fs::read_to_string(root.join(rel)).expect(rel);
            s[..s.floor_char_boundary(len.min(s.len()))].to_owned()
        };
        let prose = read_slice("DESIGN.md", 4000);
        let wire_rs = read_slice("crates/mu-base/src/wire.rs", 16_000);
        let wire_rs_new = wire_rs.replacen("pub const WIRE", "pub const WIRE_NEXT", 1);

        let status = |tokens_out: u64, cost: f64| StatusSnapshot {
            model_id: "anthropic/claude-opus-4-6".into(),
            model_name: "Opus 4.6".into(),
            reasoning: true,
            thinking: "high".into(),
            subscription: true,
            context_tokens: Some(42_000 + tokens_out),
            context_window: 200_000,
            cost,
            tokens_in: 120_000,
            tokens_out,
            title: Some("Wire byte reduction".into()),
            session_path: Some("/home/u/.mu/sessions/2026-12-25-019b.jsonl".into()),
            local_dir: Some("/home/u/.mu/sessions/2026-12-25-019b.local".into()),
            git: Some(GitInfo { branch: Some("perf/wire".into()), dirty: 2, ..Default::default() }),
            usage: Some(ProviderUsage {
                provider: "anthropic".into(),
                windows: vec![QuotaWindow {
                    label: "5h".into(),
                    used_percent: 25.0,
                    resets_in: Duration::from_secs(9000),
                }],
            }),
            permissions: PermissionMode::Yolo,
            cache: Some(CacheStatus {
                input: 1000,
                cache_read: 40_000,
                cache_write: 0,
                at_ms: 1_766_646_000_000,
                changed: None,
            }),
            repo: Some(Box::new(GithubRepo { host: "github.com".into(), owner: "jacobhak".into(), name: "mu".into() })),
            ..Default::default()
        };

        for include_file_changes in [false, true] {
            let mut adapter = AgentAdapter::new();
            let mut baseline_bytes = 0usize;
            let mut lines: Vec<(String, bool)> = Vec::new();
            let mut push = |e: AgentEvent, is_live: bool| {
                let raw = to_line(&AgentLine::Event(WireEvent::Event(
                    serde_json::from_value(serde_json::to_value(&e).unwrap()).unwrap(),
                )));
                baseline_bytes += raw.len() + 1;
                let adapted = to_line(&AgentLine::Event(adapter.event(e)));
                lines.push((adapted, is_live));
            };

            push(AgentEvent::TurnStart, false);
            push(AgentEvent::Timing(Timing::Turn { started_ms: 1_766_646_000_000, duration_ms: None }), false);
            let edit_args = json!({"input": "@@:open crates/mu-base/src/wire.rs\n@@:find\npub const WIRE\n@@:rep\npub const WIRE_NEXT\n"});
            push(AgentEvent::ToolStart { id: "c1".into(), name: "edit".into(), args: edit_args, builtin: true }, false);
            let changes = if include_file_changes {
                vec![FileChange {
                    path: PathBuf::from("/repo/crates/mu-base/src/wire.rs"),
                    old: Some(wire_rs.clone()),
                    new: Some(wire_rs_new.clone()),
                }]
            } else {
                vec![]
            };
            push(
                AgentEvent::ToolEnd {
                    id: "c1".into(),
                    name: "edit".into(),
                    output: ToolOutput {
                        text: "Edited crates/mu-base/src/wire.rs".into(),
                        is_error: false,
                        display: Some("--- a/wire.rs\n+++ b/wire.rs\n-pub const WIRE\n+pub const WIRE_NEXT\n".into()),
                        details: None,
                        meta: Some(ToolMeta::File(FileMeta {
                            path: "crates/mu-base/src/wire.rs".into(),
                            ..Default::default()
                        })),
                        images: vec![],
                        changes,
                    },
                },
                false,
            );
            let bash_lines: Vec<String> = (0..50).map(|i| format!("test wire::case_{i:02} ... ok\n")).collect();
            for l in &bash_lines {
                push(AgentEvent::ToolOutput { id: "c2".into(), chunk: l.clone() }, true);
            }
            let bash_all = bash_lines.concat();
            push(
                AgentEvent::ToolEnd {
                    id: "c2".into(),
                    name: "bash".into(),
                    output: ToolOutput {
                        text: format!("{bash_all}\nWall time: 2.0s"),
                        is_error: false,
                        display: None,
                        details: None,
                        meta: Some(ToolMeta::Bash(BashMeta {
                            output_end: bash_all.len(),
                            exit_code: Some(0),
                            ..Default::default()
                        })),
                        images: vec![],
                        changes: vec![],
                    },
                },
                false,
            );
            let mut tail = String::new();
            for step in 0..15 {
                tail.push_str(&format!("job step {step}: compiling mu-base crate ... ok\n"));
                push(AgentEvent::JobOutput { id: "bg1".into(), tail: tail.clone() }, false);
                push(AgentEvent::Status(status(100 + step * 50, 0.05 + step as f64 * 0.01)), false);
            }
            // Split prose strictly on UTF-8 char boundaries so zero bytes are dropped.
            let mut pos = 0;
            while pos < prose.len() {
                let mut end = (pos + 14).min(prose.len());
                while end < prose.len() && !prose.is_char_boundary(end) {
                    end += 1;
                }
                push(AgentEvent::Text(prose[pos..end].to_owned()), true);
                pos = end;
            }
            push(AgentEvent::BlockEnd, false);
            push(AgentEvent::TurnEnd { aborted: false }, false);

            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let counted = Arc::new(AtomicUsize::new(0));
            let mut writer = WireWriter::new(CountingWrite { inner: server_io, bytes: counted.clone() });
            writer.enable_deflate_v1();
            let sender = tokio::spawn(async move {
                let mut batch = 0usize;
                for (i, (line, is_live)) in lines.iter().enumerate() {
                    writer.queue_json(line);
                    if *is_live {
                        batch += 1;
                        if batch >= 4 {
                            writer.flush().await.unwrap();
                            batch = 0;
                        }
                    } else if i + 1 == lines.len() {
                        writer.flush().await.unwrap();
                        batch = 0;
                    }
                }
                writer.shutdown().await.unwrap();
            });
            let mut reader = WireReader::new(client_io, 4 * 1024 * 1024);
            reader.enable_deflate_v1(Direction::AgentToClient);
            let mut got_text = String::new();
            let mut got_bash_end = None;
            let mut got_tail = String::new();
            let mut got_status_tokens = 0u64;
            while let ReadFrame::Value(v) = reader.next_frame().await.unwrap() {
                if let Some(t) = v["event"]["Event"]["Text"].as_str() {
                    got_text.push_str(t);
                }
                if v["event"]["Event"]["ToolEnd"]["id"] == json!("c2") {
                    got_bash_end = v["event"]["Event"]["ToolEnd"]["output"]["text"].as_str().map(str::to_owned);
                }
                if let Some(t) = v["event"]["Event"]["JobOutput"]["tail"].as_str() {
                    got_tail = t.to_owned();
                }
                if let Some(tok) = v["event"]["Event"]["Status"]["tokens_out"].as_u64() {
                    got_status_tokens = tok;
                }
            }
            sender.await.unwrap();
            assert_eq!(got_text, prose);
            assert_eq!(got_bash_end.as_deref(), Some(format!("{bash_all}\nWall time: 2.0s").as_str()));
            assert_eq!(got_tail, tail);
            assert_eq!(got_status_tokens, 100 + 14 * 50);

            let compressed = counted.load(Ordering::Relaxed);
            let reduction = 1.0 - (compressed as f64 / baseline_bytes as f64);
            assert!(
                reduction >= 0.80,
                "include_file_changes={include_file_changes}: expected >= 80% wire byte reduction, got {:.1}% ({compressed} B / {baseline_bytes} B)",
                reduction * 100.0
            );
        }
    }
}
