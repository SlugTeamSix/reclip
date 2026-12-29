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
    use std::borrow::Cow;

    const START: &[u8] = &[0, 0, 0, 1];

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
            let (mut idr, mut vcl, mut sps, mut pps) = (false, false, false, false);
            for nal in nal_units(&annex) {
                match nal[0] & 31 {
                    1..=4 => vcl = true,
                    5 => idr = true,
                    7 => sps = true,
                    8 => pps = true,
                    _ => continue,
                }
                self.remember(nal);
            }
            if !idr {
                return Ok((self.started && vcl).then(|| (false, annex.into_owned())));
            }
            ensure!(
                !self.sps.is_empty() && !self.pps.is_empty(),
                "H.264 encoder omitted its sequence headers"
            );
            self.started = true;
            if sps && pps {
                return Ok(Some((true, annex.into_owned())));
            }

            let mut out = Vec::with_capacity(annex.len() + self.sps.len() + self.pps.len() + 8);
            let mut push = |nal: &[u8]| {
                out.extend_from_slice(START);
                out.extend_from_slice(nal);
            };
            // Keep an access unit delimiter (if supplied) first.
            let mut nals = nal_units(&annex).peekable();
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
        let mut out = Vec::with_capacity(data.len());
        while !data.is_empty() {
            let nal = take_nal(&mut data, width)?;
            out.extend_from_slice(START);
            out.extend_from_slice(nal);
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
    fn rejects_truncated_lengths_and_missing_parameter_sets() {
        let mut parse = AccessUnits::default();
        assert!(parse.packet(&[255, 255, 255, 255, 7]).is_err());
        assert!(parse.packet(IDR).is_err());
    }
}

#[cfg(test)]
mod interop;
