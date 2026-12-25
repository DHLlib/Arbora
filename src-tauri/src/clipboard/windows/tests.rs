//! Pure format tests and a private movable HGLOBAL. Never open the clipboard.
use super::*;
use std::slice;

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn only_matching_sequence_can_reuse_pending_move() {
    let same = read_selection(Some("42"), "42", || panic!("must not read external data"));
    assert_eq!(same.unwrap(), (true, vec![]));
    let paths = vec![PathBuf::from(r"C:\one")];
    let newer = read_selection(Some("42"), "43", || Ok(Some(encode(&paths, false)?)));
    assert_eq!(newer.unwrap(), (false, paths));
    assert_eq!(
        read_selection(None, "43", || Ok(None)).unwrap(),
        (false, vec![])
    );
    assert!(read_selection(Some("42"), "43", || Ok(Some(vec![]))).is_err());
}

#[test]
fn explorer_format_has_real_paths_and_a_double_terminator() {
    let paths = [
        PathBuf::from(r"\\?\C:\设计 文档\📝.txt"),
        PathBuf::from(r"\\?\UNC\server\share\目录"),
    ];
    let bytes = encode(&paths, false).unwrap();
    assert_eq!(HEADER, 20);
    assert_eq!(&bytes[..4], &[20, 0, 0, 0]);
    assert_eq!(&bytes[4..16], &[0; 12]);
    assert_eq!(&bytes[16..20], &[1, 0, 0, 0]);
    assert_eq!(
        &bytes[20..],
        wide("C:\\设计 文档\\📝.txt\0\\\\server\\share\\目录\0\0")
    );
    assert_eq!(
        decode(&bytes).unwrap(),
        [
            PathBuf::from(r"C:\设计 文档\📝.txt"),
            PathBuf::from(r"\\server\share\目录"),
        ]
    );
    assert_eq!(
        encode(&paths, true).unwrap(),
        wide("C:\\设计 文档\\📝.txt\r\n\\\\server\\share\\目录\0")
    );
}

#[test]
fn private_block_preserves_long_names_and_does_not_need_a_window() {
    let path = PathBuf::from(format!("D:\\{}文档", "folder\\".repeat(80)));
    let bytes = encode(std::slice::from_ref(&path), false).unwrap();
    let block = OwnedBlock::new(&bytes).unwrap();
    let len = unsafe { GlobalSize(block.0) };
    assert!(len >= bytes.len());
    let data = unsafe { GlobalLock(block.0) };
    assert!(!data.is_null());
    let copy = unsafe { slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec();
    unsafe {
        GlobalUnlock(block.0);
    }
    assert_eq!(decode(&copy).unwrap(), [path]);
}

#[test]
fn legacy_drop_and_allocator_padding() {
    let mut block = vec![0; 24];
    block[0] = 24;
    block.extend_from_slice(b"C:\\one\0D:\\two\0\0\xff");
    assert_eq!(
        decode(&block).unwrap(),
        [PathBuf::from(r"C:\one"), PathBuf::from(r"D:\two")]
    );
    assert!(decode(&block[..block.len() - 2]).is_err());
}

#[test]
fn malformed_drop_never_returns_a_partial_selection() {
    let valid = encode(&[PathBuf::from(r"C:\one")], false).unwrap();
    for n in 0..valid.len() {
        assert!(decode(&valid[..n]).is_err());
    }
    for offset in [0u32, 19, 21, u32::MAX] {
        let mut bad = valid.clone();
        bad[..4].copy_from_slice(&offset.to_le_bytes());
        assert!(decode(&bad).is_err());
    }
    for tail in [
        "\0\0",
        "C:\\good\0relative\0\0",
        "C:relative\0\0",
        "\\\\.\\PhysicalDrive0\0\0",
    ] {
        let mut bad = valid[..HEADER].to_vec();
        bad.extend(wide(tail));
        assert!(decode(&bad).is_err());
    }
    let mut bad = valid.clone();
    bad[HEADER + 6..HEADER + 8].copy_from_slice(&0xd800u16.to_le_bytes());
    assert!(decode(&bad).is_err());
}
