/// Iterate over Annex B NAL units, including their NAL header and any emulation
/// prevention bytes. Delimiters and leading/trailing zero bytes are excluded.
pub fn nal_units(mut data: &[u8]) -> impl Iterator<Item = &[u8]> {
    use memchr::memmem::find;
    const START: &[u8] = &[0, 0, 1];
    data = find(data, START).map_or(&[], |i| &data[i + 3..]);
    std::iter::from_fn(move || {
        while !data.is_empty() {
            let end = find(data, START).unwrap_or(data.len());
            let mut nal = &data[..end];
            data = data.get(end + 3..).unwrap_or_default();
            // Covers the extra zero of a four-byte start code.
            while let Some(rest) = nal.strip_suffix(&[0]) {
                nal = rest;
            }
            if !nal.is_empty() {
                return Some(nal);
            }
        }
        None
    })
}

#[cfg(any(windows, test))]
pub(crate) use normalize::AccessUnits;

#[cfg(any(windows, test))]
mod normalize {
    use super::nal_units;
    use anyhow::{Context, Result, ensure};
    use std::{borrow::Cow, ops::Range};

    const START: &[u8] = &[0, 0, 0, 1];

    /// H.264 filler_data_rbsp() is zero or more ff_byte values followed
    /// by rbsp_trailing_bits(). The header must also have nal_ref_idc = 0.
    /// Keep SEI (including timing), unknown extensions and malformed units.
    fn filler(nal: &[u8]) -> bool {
        matches!(nal, [0x0c, padding @ .., 0x80] if padding.iter().all(|&b| b == 0xff))
    }

    // nal_units finds a three-byte start code. Include an optional fourth
    // zero byte when counting and removing the filler from the same sample.
    fn filler_span(data: &[u8], nal: &[u8]) -> Range<usize> {
        let mut span = data
            .subslice_range(nal)
            .expect("NAL belongs to this sample");
        span.start -= 3;
        if span.start > 0 && data[span.start - 1] == 0 {
            span.start -= 1;
        }
        span.start..span.end
    }

    /// Only padded Annex B samples need this second pass. Copy the original
    /// spans around each filler, including slice and SEI bytes and delimiters.
    fn unpadded(data: &[u8], padding: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() - padding);
        let mut from = 0;
        for nal in nal_units(data).filter(|n| filler(n)) {
            let range = filler_span(data, nal);
            out.extend_from_slice(&data[from..range.start]);
            from = range.end;
        }
        out.extend_from_slice(&data[from..]);
        out
    }

    /// Hardware encoders differ in whether they repeat the sequence headers
    /// in-band. Each independent clip must be decodable from its first IDR.
    #[derive(Default)]
    pub(crate) struct AccessUnits {
        sps: Vec<u8>,
        pps: Vec<u8>,
        length_size: Option<usize>,
        started: bool,
    }

    impl AccessUnits {
        fn remember(&mut self, nal: &[u8]) {
            let dst = match nal[0] & 31 {
                7 => &mut self.sps,
                8 => &mut self.pps,
                _ => return,
            };
            dst.clear();
            dst.extend_from_slice(nal);
        }

        /// MF_MT_MPEG_SEQUENCE_HEADER usually contains Annex B. Some drivers
        /// put an AVCDecoderConfigurationRecord here instead.
        pub(crate) fn sequence_header(&mut self, bytes: &[u8]) -> Result<()> {
            if bytes.first() != Some(&1) {
                for nal in nal_units(bytes) {
                    self.remember(nal);
                }
                return Ok(());
            }
            let header = bytes.get(..6).context("Truncated AVC configuration")?;
            let width = usize::from(header[4] & 3) + 1;
            ensure!(width != 3, "Invalid AVC length size");
            let mut data = &bytes[6..];
            let mut count = header[5] & 31;
            for kind in [7, 8] {
                if kind == 8 {
                    count = *data.first().context("Missing AVC PPS count")?;
                    data = &data[1..];
                }
                for _ in 0..count {
                    let nal = take_nal(&mut data, 2)?;
                    ensure!(nal[0] & 31 == kind, "Invalid AVC parameter set");
                    self.remember(nal);
                }
            }
            self.length_size = Some(width);
            Ok(())
        }

        /// Omit parameter-only packets and pre-roll. Most frames require just
        /// one copy, directly from a locked MF buffer to replay storage.
        pub(crate) fn packet(&mut self, bytes: &[u8]) -> Result<Option<(bool, Vec<u8>)>> {
            if bytes.is_empty() {
                return Ok(None);
            }
            let annex = self.as_annex_b(bytes)?;
            // Length-prefixed samples were checked before conversion, where
            // the exact NAL boundaries are known. If an advertised length
            // format failed to parse, leave ambiguous fallback bytes alone.
            let check_padding = self.length_size.is_none() && matches!(annex, Cow::Borrowed(_));
            let mut padding = 0;
            let mut body_len = 0;
            let (mut idr, mut vcl, mut sps, mut pps) = (false, false, false, false);
            for nal in nal_units(&annex) {
                match nal[0] & 31 {
                    1..=4 => vcl = true,
                    5 => idr = true,
                    kind @ (7 | 8) => {
                        sps |= kind == 7;
                        pps |= kind == 8;
                        self.remember(nal);
                        continue;
                    }
                    12 if check_padding && filler(nal) => {
                        padding += filler_span(&annex, nal).len();
                        continue;
                    }
                    _ => {}
                }
                // Header repair rewrites even three-byte start codes with
                // four bytes. Underestimating by one can double a retained IDR.
                body_len += START.len() + nal.len();
            }
            if idr {
                ensure!(
                    !self.sps.is_empty() && !self.pps.is_empty(),
                    "H.264 encoder omitted its sequence headers"
                );
                self.started = true;
            } else if !self.started || !vcl {
                return Ok(None);
            }
            if !idr || (sps && pps) {
                let data = if padding > 0 {
                    unpadded(&annex, padding)
                } else {
                    annex.into_owned()
                };
                return Ok(Some((idr, data)));
            }

            // Rebuild an IDR with missing headers directly into replay storage.
            let mut out =
                Vec::with_capacity(body_len + self.sps.len() + self.pps.len() + 2 * START.len());
            let mut push = |nal: &[u8]| {
                out.extend_from_slice(START);
                out.extend_from_slice(nal);
            };
            // Keep an access unit delimiter (if supplied) first.
            let mut nals = nal_units(&annex)
                .filter(|n| padding == 0 || !filler(n))
                .peekable();
            if let Some(aud) = nals.next_if(|n| n[0] & 31 == 9) {
                push(aud);
            }
            push(&self.sps);
            push(&self.pps);
            for nal in nals.filter(|n| !matches!(n[0] & 31, 7 | 8)) {
                push(nal);
            }
            Ok(Some((true, out)))
        }

        fn as_annex_b<'a>(&self, data: &'a [u8]) -> Result<Cow<'a, [u8]>> {
            // When the codec explicitly announces length-prefixed data, try
            // that first. A four-byte length of 0x000001xx resembles Annex B.
            if let Some(width) = self.length_size
                && let Ok(bytes) = convert_lengths(data, width)
            {
                return Ok(Cow::Owned(bytes));
            }
            if data.iter().find(|&&b| b != 0) == Some(&1) && data.starts_with(&[0, 0]) {
                return Ok(Cow::Borrowed(data));
            }
            convert_lengths(data, 4).map(Cow::Owned)
        }
    }

    fn take_nal<'a>(data: &mut &'a [u8], width: usize) -> Result<&'a [u8]> {
        let prefix = data.get(..width).context("Truncated H.264 length")?;
        let len = prefix
            .iter()
            .fold(0_usize, |n, &b| (n << 8) | usize::from(b));
        ensure!(len > 0, "Empty H.264 NAL");
        let nal = data[width..].get(..len).context("Truncated H.264 NAL")?;
        *data = &data[width + len..];
        Ok(nal)
    }

    fn convert_lengths(mut data: &[u8], width: usize) -> Result<Vec<u8>> {
        // For short lengths, count prefixes without scanning the encoded
        // slices. A four-byte length already occupies the replacement space.
        let mut capacity = data.len();
        if width < START.len() {
            let mut rest = data;
            while !rest.is_empty() {
                take_nal(&mut rest, width)?;
                capacity += START.len() - width;
            }
        }
        let mut out = Vec::with_capacity(capacity);
        let mut padded = false;
        while !data.is_empty() {
            let nal = take_nal(&mut data, width)?;
            // Test the exact length-delimited NAL. Annex B parsing would
            // discard trailing zero bytes and could mask invalid padding.
            if filler(nal) {
                padded = true;
                continue;
            }
            out.extend_from_slice(START);
            out.extend_from_slice(nal);
        }
        if padded {
            out.shrink_to_fit();
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &[u8] = &[0, 0, 0, 1, 0x67, 66, 0, 0, 1, 0x68, 2];
    const IDR: &[u8] = &[0, 0, 1, 0x65, 3];
    const P: &[u8] = &[0, 0, 0, 1, 0x41, 4];

    #[test]
    fn parses_both_start_codes_and_preserves_emulation_prevention() {
        let input = [
            0, 0, 0, 0, 1, 0x67, 0, 0, 3, 1, 0, 0, 1, 0, 0, 1, 0x68, 2, 0, 0,
        ];
        let nals: Vec<_> = nal_units(&input).collect();
        assert_eq!(nals, [&input[5..10], &input[16..18]]);
        assert_eq!(nal_units(&[0, 0, 1]).count(), 0);
        assert_eq!(nal_units(&[0, 0, 3, 1, 4]).count(), 0);
    }

    #[test]
    fn key_packets_are_independent() {
        let mut parse = AccessUnits::default();
        assert!(parse.packet(P).unwrap().is_none());
        assert!(parse.packet(HEADER).unwrap().is_none());
        for _ in 0..2 {
            let (key, data) = parse.packet(IDR).unwrap().unwrap();
            assert!(key);
            assert_eq!(
                nal_units(&data).collect::<Vec<_>>(),
                [&[0x67, 66], &[0x68, 2], &[0x65, 3]]
            );
            assert_eq!(parse.packet(P).unwrap(), Some((false, P.to_vec())));
        }
        let all = [HEADER, IDR].concat();
        assert_eq!(parse.packet(&all).unwrap(), Some((true, all)));
    }

    #[test]
    fn preserves_aud_and_replaces_partial_header() {
        let mut parse = AccessUnits::default();
        parse.sequence_header(HEADER).unwrap();
        let data = [&[0, 0, 1, 9, 6, 0, 0, 1, 0x67, 77][..], IDR].concat();
        let (_, out) = parse.packet(&data).unwrap().unwrap();
        assert_eq!(
            nal_units(&out).collect::<Vec<_>>(),
            [&[9, 6], &[0x67, 77], &[0x68, 2], &[0x65, 3]]
        );
    }

    #[test]
    fn avcc_length_that_looks_like_start_code() {
        let config = [1, 66, 0, 45, 255, 225, 0, 2, 0x67, 66, 1, 0, 2, 0x68, 2];
        let mut parse = AccessUnits::default();
        for end in 1..config.len() {
            assert!(parse.sequence_header(&config[..end]).is_err());
        }
        parse.sequence_header(&config).unwrap();
        let mut input = vec![0, 0, 1, 0, 0x65];
        input.resize(260, 1);
        let (_, out) = parse.packet(&input).unwrap().unwrap();
        assert_eq!(nal_units(&out).last().unwrap(), &input[4..]);
    }

    #[test]
    fn short_prefixes_retain_only_the_rewritten_packet_size() {
        let mut parse = AccessUnits::default();
        parse.sequence_header(HEADER).unwrap();
        let mut key = IDR.to_vec();
        key.resize(64 * 1024, 0x55);
        let (_, packet) = parse.packet(&key).unwrap().unwrap();
        assert_eq!(packet.len(), packet.capacity(), "repaired Annex B keyframe");
        assert_eq!(nal_units(&packet).last().unwrap(), &key[3..]);

        for width in [1usize, 2, 4] {
            let mut config = [1, 66, 0, 45, 255, 225, 0, 2, 0x67, 66, 1, 0, 2, 0x68, 2];
            config[4] = 0xfc | (width as u8 - 1);
            parse.sequence_header(&config).unwrap();
            let delta = [0x41; 200];
            let prefix = (delta.len() as u32).to_be_bytes();
            let input = [&prefix[4 - width..], &delta].concat().repeat(100);
            let (idr, packet) = parse.packet(&input).unwrap().unwrap();
            assert!(!idr);
            assert_eq!(packet.len(), packet.capacity(), "length width {width}");
            assert_eq!(nal_units(&packet).count(), 100);
            assert!(nal_units(&packet).all(|unit| unit == delta));
        }
    }

    #[test]
    fn rejects_truncated_lengths_and_missing_parameter_sets() {
        let mut parse = AccessUnits::default();
        assert!(parse.packet(&[255, 255, 255, 255, 7]).is_err());
        assert!(parse.packet(IDR).is_err());
    }

    #[test]
    fn strips_only_filler_from_multi_slice_pictures() {
        let mut parse = AccessUnits::default();
        let aud = &[0, 0, 0, 1, 9, 0xf0][..];
        // SEI payload type 3 also represents padding. Leave the entire SEI intact.
        let sei = &[0, 0, 1, 6, 3, 2, 0xff, 0xff, 0x80][..];
        let slice = &[0, 0, 0, 1, 0x65, 0, 0, 3, 1, 0x80][..];
        let filler = &[0, 0, 0, 1, 0x0c, 0xff, 0xff, 0x80][..];
        let short = &[0, 0, 1, 0x0c, 0x80][..];
        assert!(parse.packet(filler).unwrap().is_none());
        assert!(parse.packet(&[P, filler].concat()).unwrap().is_none());
        let input = [aud, HEADER, sei, IDR, filler, short, slice, filler].concat();
        let expected = [aud, HEADER, sei, IDR, slice].concat();
        assert_eq!(parse.packet(&input).unwrap().unwrap(), (true, expected));
        let delta = [aud, sei, P, short, P, filler].concat();
        let expected = [aud, sei, P, P].concat();
        assert_eq!(parse.packet(&delta).unwrap().unwrap(), (false, expected));
        assert!(parse.packet(filler).unwrap().is_none());
        assert_eq!(parse.packet(P).unwrap().unwrap(), (false, P.to_vec()));
    }

    #[test]
    fn does_not_retain_large_padding_allocations_when_repairing_headers() {
        let mut parse = AccessUnits::default();
        parse.sequence_header(HEADER).unwrap();
        let mut pad = vec![0, 0, 0, 1, 12];
        pad.resize(128 * 1024, 0xff);
        pad.push(0x80);
        pad.extend_from_slice(&[0, 0, 0, 1, 12, 0x80].repeat(128));
        for (key, frame) in [(true, IDR), (false, P)] {
            let (idr, data) = parse.packet(&[frame, &pad].concat()).unwrap().unwrap();
            assert_eq!(idr, key);
            assert!(data.capacity() < 64);
            let kinds: Vec<_> = nal_units(&data).map(|n| n[0] & 31).collect();
            assert_eq!(kinds, if idr { vec![7, 8, 5] } else { vec![1] });
        }
    }

    #[test]
    fn preserves_invalid_filler_even_beside_genuine_padding() {
        let mut parse = AccessUnits::default();
        let mut original = [HEADER, IDR].concat();
        for suspicious in [
            &[0x0c][..],
            &[0x0c, 0xff],
            &[0x0c, 0xff, 0x81],
            &[0x0c, 0xfe, 0x80],
            &[0x0c, 0x80, 0x80],
            &[0x2c, 0xff, 0x80], // nonzero nal_ref_idc
            &[0x8c, 0xff, 0x80], // forbidden_zero_bit
            &[0x06, 0xff, 0x80], // SEI
        ] {
            original.extend_from_slice(&[0, 0, 1]);
            original.extend_from_slice(suspicious);
        }
        let mut padded = original.clone();
        padded.extend_from_slice(&[0, 0, 0, 1, 12, 0xff, 0x80]);
        for input in [&original, &padded] {
            assert_eq!(parse.packet(input).unwrap().unwrap().1, original);
        }
    }

    #[test]
    fn length_prefixed_padding_respects_exact_boundaries() {
        for width in [1usize, 2, 4] {
            let mut config = [1, 66, 0, 45, 255, 225, 0, 2, 0x67, 66, 1, 0, 2, 0x68, 2];
            config[4] = 0xfc | (width as u8 - 1);
            let mut parse = AccessUnits::default();
            parse.sequence_header(&config).unwrap();
            // A length of 268 could be mistaken for 00 00 01 0c in Annex B.
            let len = if width == 1 { 200 } else { 268 };
            let mut picture = vec![0x65; len];
            picture[1..5].copy_from_slice(&[0, 0, 3, 1]);
            let mut filler = vec![0xff; len];
            filler[0] = 12;
            filler[len - 1] = 0x80;
            let malformed = [12, 0xff, 0x80, 0]; // last byte is part of this NAL
            let mut encoded = Vec::new();
            let mut expected = Vec::new();
            for nal in [&[0x67, 66][..], &[0x68, 2], &picture, &filler, &malformed] {
                encoded.extend_from_slice(&(nal.len() as u32).to_be_bytes()[4 - width..]);
                encoded.extend_from_slice(nal);
                if nal != filler {
                    expected.extend_from_slice(&[0, 0, 0, 1]);
                    expected.extend_from_slice(nal);
                }
            }
            let (idr, output) = parse.packet(&encoded).unwrap().unwrap();
            assert!(idr);
            assert_eq!(output, expected);
            assert!(output.capacity() < encoded.len());
            encoded.pop();
            assert!(parse.packet(&encoded).is_err());
        }
    }

    #[test]
    fn ambiguous_framing_keeps_original_annex_b_bytes() {
        let mut parse = AccessUnits::default();
        parse
            .sequence_header(&[1, 66, 0, 45, 255, 225, 0, 2, 0x67, 66, 1, 0, 2, 0x68, 2])
            .unwrap();
        let input = [HEADER, IDR, &[0, 0, 1, 12, 0xff, 0x80]].concat();
        assert_eq!(parse.packet(&input).unwrap().unwrap(), (true, input));
    }
}

#[cfg(test)]
mod interop;
