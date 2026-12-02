//! Synthetic radiotap headers only; no captured packets or addresses.
use radiotap::{
    field::{self, AntennaSignal, Header, Kind},
    Error, Radiotap, RadiotapIterator,
};

const SIGNAL: u32 = 1 << 5;
const ANTENNA: u32 = 1 << 11;
const RESET: u32 = 1 << 29;
const VENDOR: u32 = 1 << 30;
const EXT: u32 = 1 << 31;

fn header(words: &[u32], body: &[u8]) -> Vec<u8> {
    let length = 4 + 4 * words.len() + body.len();
    let mut bytes = vec![0, 0];
    bytes.extend_from_slice(&(length as u16).to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend_from_slice(body);
    bytes
}

fn signals(bytes: &[u8]) -> Vec<(usize, i8)> {
    RadiotapIterator::from_bytes(bytes)
        .unwrap()
        .into_iter()
        .map(Result::unwrap)
        .filter(|(kind, _)| *kind == Kind::AntennaSignal)
        .map(|(_, data)| {
            let offset = data.as_ptr() as usize - bytes.as_ptr() as usize;
            (
                offset,
                field::from_bytes::<AntennaSignal>(data).unwrap().value,
            )
        })
        .collect()
}

#[test]
fn he_reset_reproduces_minus_21_to_plus_126_and_preserves_chains() {
    // Offsets: signal 16, padding 17, HE 18..30, chains 30/31 and 32/33.
    // The old parser reads chains at padding 17 and HE offset 19, ending with +126.
    let mut body = vec![(-21i8) as u8, 0];
    let mut he = [0; 12];
    he[1] = 126;
    body.extend_from_slice(&he);
    body.extend_from_slice(&[(-55i8) as u8, 0, (-60i8) as u8, 1]);
    let bytes = header(
        &[
            SIGNAL | (1 << 23) | RESET | EXT,
            SIGNAL | ANTENNA | RESET | EXT,
            SIGNAL | ANTENNA,
        ],
        &body,
    );
    let parsed = Radiotap::from_bytes(&bytes).unwrap();
    assert_eq!(parsed.antenna_signal.unwrap().value, -21);
    assert_eq!(signals(&bytes), [(16, -21), (30, -55), (32, -60)]);
    // Other single-value fields keep their existing last-value behavior.
    assert_eq!(parsed.antenna.unwrap().value, 1);
}

#[test]
fn missing_initial_signal_uses_first_correct_chain_after_he() {
    let mut body = vec![126; 12];
    body.extend_from_slice(&[(-55i8) as u8, 0, (-60i8) as u8, 1]);
    let bytes = header(
        &[
            (1 << 23) | RESET | EXT,
            SIGNAL | ANTENNA | RESET | EXT,
            SIGNAL | ANTENNA,
        ],
        &body,
    );
    assert_eq!(signals(&bytes), [(28, -55), (30, -60)]);
    assert_eq!(
        Radiotap::from_bytes(&bytes)
            .unwrap()
            .antenna_signal
            .unwrap()
            .value,
        -55
    );
}

#[test]
fn full_he_psdu_lsig_layout_matches_documented_offsets() {
    let mut bytes = header(&[0xacd0402a, 0xa0000820, 0x00000820], &[0; 58]);
    bytes[22] = (-21i8) as u8;
    bytes[54] = 126; // HE data2, never an antenna signal.
    bytes[70..74].copy_from_slice(&[(-55i8) as u8, 0, (-60i8) as u8, 1]);
    assert_eq!(signals(&bytes), [(22, -21), (70, -55), (72, -60)]);
    assert_eq!(
        Radiotap::from_bytes(&bytes)
            .unwrap()
            .antenna_signal
            .unwrap()
            .value,
        -21
    );
}

#[test]
fn each_unexposed_field_consumes_its_alignment_and_size() {
    for (bit, align, size) in [(23, 2, 12), (24, 2, 12), (25, 2, 6), (26, 1, 1), (27, 2, 4)] {
        let start = (13 + align - 1) & !(align - 1);
        let mut body = vec![0; start + size - 12];
        body[0] = (-21i8) as u8;
        body.extend_from_slice(&[(-55i8) as u8]);
        let bytes = header(&[SIGNAL | (1 << bit) | RESET | EXT, SIGNAL], &body);
        assert_eq!(
            signals(&bytes),
            [(12, -21), (start + size, -55)],
            "bit {}",
            bit
        );
    }
}

#[test]
fn unexposed_fields_still_report_truncation() {
    for (bit, size) in [(23, 12), (24, 12), (25, 6), (26, 1), (27, 4)] {
        let bytes = header(&[1 << bit], &vec![0; size - 1]);
        assert!(matches!(
            Radiotap::from_bytes(&bytes),
            Err(Error::IncompleteError)
        ));
    }
}

#[test]
fn legal_repeated_signal_and_other_fields_remain_in_iterator() {
    let bytes = header(
        &[SIGNAL | ANTENNA | RESET | EXT, SIGNAL | ANTENNA],
        &[(-21i8) as u8, 0, (-55i8) as u8, 1],
    );
    assert_eq!(signals(&bytes), [(12, -21), (14, -55)]);
    assert_eq!(
        RadiotapIterator::from_bytes(&bytes)
            .unwrap()
            .into_iter()
            .count(),
        4
    );
    let parsed = Radiotap::from_bytes(&bytes).unwrap();
    assert_eq!(parsed.antenna_signal.unwrap().value, -21);
    assert_eq!(parsed.antenna.unwrap().value, 1);
}

#[test]
fn field_12_is_not_dbm_and_positive_dbm_is_not_clamped() {
    let bytes = header(&[1 << 12], &[126]);
    let parsed = Radiotap::from_bytes(&bytes).unwrap();
    assert!(parsed.antenna_signal.is_none());
    assert_eq!(parsed.antenna_signal_db.unwrap().value, 126);
    let bytes = header(&[SIGNAL], &[126]);
    assert_eq!(
        Radiotap::from_bytes(&bytes)
            .unwrap()
            .antenna_signal
            .unwrap()
            .value,
        126
    );
}

#[test]
fn malformed_tlv_with_reset_still_stops_and_uses_it_len() {
    // Deliberately malformed: TLV requires all higher bitmap bits to be unset.
    let mut bytes = header(
        &[SIGNAL | (1 << 28) | RESET | EXT, SIGNAL],
        &[(-21i8) as u8, 126],
    );
    let it_len = bytes.len();
    bytes.extend_from_slice(&[0xaa, 0xbb, 0xcc]);
    assert_eq!(signals(&bytes), [(12, -21)]);
    let (parsed, rest) = Radiotap::parse(&bytes).unwrap();
    assert_eq!(parsed.antenna_signal.unwrap().value, -21);
    assert_eq!(rest, &bytes[it_len..]);
    let (_, rest) = RadiotapIterator::parse(&bytes).unwrap();
    assert_eq!(rest, [0xaa, 0xbb, 0xcc]);
}

#[test]
fn valid_terminal_tlv_preserves_prior_signal_and_frame_rest() {
    // TLV is the last bitmap field. Its list starts at offset 12, aligned to 4.
    // A vendor TLV has type=30, length=11 (excluding its 4-byte prefix/padding).
    // Data: synthetic OUI, subtype, presence type, reserved, three vendor bytes.
    // https://www.radiotap.org/fields/TLV.html
    let mut bytes = header(
        &[SIGNAL | (1 << 28)],
        &[
            (-21i8) as u8,
            0,
            0,
            0, // Signal and alignment padding.
            30,
            0,
            11,
            0, // TLV type and length.
            0,
            0,
            0,
            7,
            0,
            0,
            0,
            0, // Vendor TLV descriptor.
            0xde,
            0xad,
            0xbe,
            0, // Vendor data and item padding to 4 bytes.
        ],
    );
    assert_eq!(bytes.len(), 28);
    bytes.extend_from_slice(&[0xaa, 0xbb, 0xcc]);
    let (iterator, rest) = RadiotapIterator::parse(&bytes).unwrap();
    assert_eq!(rest, [0xaa, 0xbb, 0xcc]);
    let mut fields = iterator.into_iter();
    assert_eq!(
        fields.next().unwrap().unwrap(),
        (Kind::AntennaSignal, &bytes[8..9])
    );
    assert!(fields.next().is_none());
    assert!(fields.next().is_none());
    let (parsed, rest) = Radiotap::parse(&bytes).unwrap();
    assert_eq!(parsed.antenna_signal.unwrap().value, -21);
    assert_eq!(rest, &bytes[28..]);
}

fn assert_short_read_is_terminal(mut bytes: Vec<u8>) {
    // Frame bytes cannot complete a field truncated at it_len.
    let it_len = bytes.len();
    bytes.extend_from_slice(&[0xaa; 16]);
    let (iterator, rest) = RadiotapIterator::parse(&bytes).unwrap();
    assert_eq!(rest, &bytes[it_len..]);
    // Exercise both public IntoIterator implementations.
    for mut fields in [(&iterator).into_iter(), iterator.clone().into_iter()] {
        assert!(matches!(fields.next(), Some(Err(Error::IncompleteError))));
        for _ in 0..3 {
            assert!(
                fields.next().is_none(),
                "short read must terminate iteration"
            );
        }
    }
    assert!(matches!(
        Radiotap::parse(&bytes),
        Err(Error::IncompleteError)
    ));
}

#[test]
fn channel_short_read_is_terminal_before_signal() {
    assert_short_read_is_terminal(header(&[(1 << 3) | SIGNAL], &[126]));
}

#[test]
fn he_short_read_is_terminal_before_reset_signal() {
    assert_short_read_is_terminal(header(&[(1 << 23) | RESET | EXT, SIGNAL], &[126]));
}

#[test]
fn vendor_descriptor_short_read_is_terminal_before_reset_signal() {
    assert_short_read_is_terminal(header(&[VENDOR | EXT, RESET | EXT, SIGNAL], &[126]));
}

#[test]
fn vendor_payload_short_read_is_terminal_before_reset_signal() {
    // Descriptor fits; skip_length=4 has only one payload byte within it_len.
    assert_short_read_is_terminal(header(
        &[VENDOR | EXT, RESET | EXT, SIGNAL],
        &[126, 0, 0, 7, 4, 0, 126],
    ));
}

#[test]
fn unknown_continuation_field_stops_even_before_later_reset() {
    let bytes = header(
        &[SIGNAL | EXT, SIGNAL | RESET | EXT, SIGNAL],
        &[(-21i8) as u8, 126, (-55i8) as u8],
    );
    assert_eq!(signals(&bytes), [(16, -21)]);
    assert_eq!(
        Radiotap::from_bytes(&bytes)
            .unwrap()
            .antenna_signal
            .unwrap()
            .value,
        -21
    );
}

#[test]
fn unknown_before_any_signal_does_not_invent_one() {
    let bytes = header(&[EXT, 1 | RESET | EXT, SIGNAL], &[126, (-55i8) as u8]);
    assert!(signals(&bytes).is_empty());
    assert!(Radiotap::from_bytes(&bytes)
        .unwrap()
        .antenna_signal
        .is_none());
}

#[test]
fn many_continuation_words_do_not_overflow_or_reset_indices() {
    let mut words = vec![EXT; 300];
    words[0] |= SIGNAL;
    // Field 9605 is unknown; it must never wrap to field 5.
    words.push(SIGNAL);
    let bytes = header(&words, &[(-21i8) as u8, 126]);
    assert_eq!(signals(&bytes), [(1208, -21)]);
}

#[test]
fn empty_continuations_can_still_reset_to_default_namespace() {
    let mut words = vec![EXT; 300];
    words[299] |= RESET;
    words.push(SIGNAL);
    let bytes = header(&words, &[(-55i8) as u8]);
    assert_eq!(signals(&bytes), [(1208, -55)]);
}

#[test]
fn vendor_payload_is_returned_and_bit_29_restores_default_fields() {
    // Signal at 16, padding 17, vendor descriptor 18..24, payload 24..27.
    let body = [
        (-21i8) as u8,
        0,
        0,
        0,
        0,
        7,
        3,
        0,
        0xde,
        0xad,
        0xbe,
        (-55i8) as u8,
    ];
    let bytes = header(&[SIGNAL | VENDOR | EXT, 1 | RESET | EXT, SIGNAL], &body);
    let fields = RadiotapIterator::from_bytes(&bytes)
        .unwrap()
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(fields.len(), 3);
    match fields[1].0 {
        Kind::VendorNamespace(Some(vendor)) => {
            assert_eq!(vendor.oui, [0, 0, 0]);
            assert_eq!(vendor.sub_namespace, 7);
            assert_eq!(vendor.skip_length, 3);
        }
        other => panic!("unexpected field {:?}", other),
    }
    assert_eq!(fields[1].1, [0xde, 0xad, 0xbe]);
    assert_eq!(signals(&bytes), [(16, -21), (27, -55)]);
    assert_eq!(
        Radiotap::from_bytes(&bytes)
            .unwrap()
            .antenna_signal
            .unwrap()
            .value,
        -21
    );
}

#[test]
fn bit_30_switches_between_vendor_namespaces() {
    let bytes = header(
        &[VENDOR | EXT, 1 | VENDOR | EXT, 1],
        &[0, 0, 0, 1, 1, 0, 0xab, 0, 0, 0, 0, 2, 2, 0, 0xcd, 0xef],
    );
    let fields = RadiotapIterator::from_bytes(&bytes)
        .unwrap()
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].1, [0xab]);
    assert_eq!(fields[1].1, [0xcd, 0xef]);
    assert!(fields
        .iter()
        .all(|(kind, _)| matches!(kind, Kind::VendorNamespace(Some(_)))));
}

#[test]
fn vendor_skip_length_must_fit_it_len_even_when_frame_bytes_follow() {
    for skip in [1u16, u16::MAX] {
        let mut bytes = header(&[VENDOR], &[0, 0, 0, 0, skip as u8, (skip >> 8) as u8]);
        bytes.extend_from_slice(&[0xaa; 8]);
        assert!(matches!(
            Radiotap::from_bytes(&bytes),
            Err(Error::IncompleteError)
        ));
    }
    // Zero-length payload exactly at the boundary is valid.
    let bytes = header(&[VENDOR], &[0; 6]);
    let fields = RadiotapIterator::from_bytes(&bytes)
        .unwrap()
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(fields[0].1.is_empty());
}

#[test]
fn truncated_vendor_descriptor_and_known_field_keep_existing_error() {
    let bytes = header(&[VENDOR], &[0; 5]);
    assert!(matches!(
        Radiotap::from_bytes(&bytes),
        Err(Error::IncompleteError)
    ));
    let mut bytes = header(&[1 << 3], &[0; 3]);
    bytes.push(0xaa); // Frame data must not complete a channel field.
    assert!(matches!(
        Radiotap::from_bytes(&bytes),
        Err(Error::IncompleteError)
    ));
}

#[test]
fn bitmap_chain_cannot_read_frame_bytes_outside_it_len() {
    let mut bytes = header(&[EXT], &[]);
    bytes.extend_from_slice(&[0; 4]);
    assert!(matches!(
        RadiotapIterator::from_bytes(&bytes),
        Err(Error::ParseError(_))
    ));
    assert!(matches!(
        field::from_bytes::<Header>(&bytes),
        Err(Error::ParseError(_))
    ));
    // Even when traversal will stop at TLV, validate every presence word.
    bytes[7] |= 0x10;
    assert!(RadiotapIterator::from_bytes(&bytes).is_err());
}

#[test]
fn invalid_short_it_len_and_incomplete_actual_header_are_rejected() {
    let mut bytes = header(&[0], &[]);
    for length in 0..8 {
        bytes[2] = length;
        assert!(matches!(
            Radiotap::from_bytes(&bytes),
            Err(Error::InvalidLength)
        ));
    }
    assert!(matches!(
        Radiotap::from_bytes(&[0, 0, 8]),
        Err(Error::ParseError(_))
    ));
    let bytes = header(&[0], &[]);
    assert!(matches!(
        Radiotap::from_bytes(&bytes[..7]),
        Err(Error::InvalidLength)
    ));
}

#[test]
fn public_header_shape_and_kind_contract_are_unchanged() {
    let header = Header {
        version: 0,
        length: 8,
        size: 8,
        present: vec![],
    };
    assert_eq!(header, Header::default());
    for bit in 23..=28 {
        assert!(matches!(Kind::new(bit), Err(Error::UnsupportedField)));
    }
}
