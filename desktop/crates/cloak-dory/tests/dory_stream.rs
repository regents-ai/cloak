//! Drive production decoding across the same token boundaries as a streaming turn.
#![cfg(feature = "fixture-pilot")]

use cloak_dory::{Error, TextStream};

#[test]
fn dory_stream_preserves_text_and_stops_at_controls() {
    for (source, expected) in [
        (
            "Très 日本 🧩 <think>hidden</think>8<|im_end|>discard",
            "Très 日本 🧩 8",
        ),
        ("<think>private</think>public<tool_call>discard", "public"),
        ("Hello<tool_response>discard", "Hello"),
        ("Visible<think>hidden", "Visible"),
        ("A < B <", "A < B <"),
        ("3 <", "3 <"),
    ] {
        for width in 1..=source.len() {
            let mut stream = TextStream::default();
            let mut answer = String::new();
            let mut take = |s: &str| {
                answer.push_str(s);
                true
            };
            for piece in source.as_bytes().chunks(width) {
                if stream.push(1000, piece, &mut take).unwrap() {
                    break;
                }
            }
            stream.finish(&mut take).unwrap();
            assert_eq!(answer, expected);
        }
    }
    let mut stream = TextStream::default();
    let mut out = String::new();
    let mut take = |s: &str| {
        out.push_str(s);
        true
    };
    assert!(!stream.push(12, &[], &mut take).unwrap());
    assert!(!stream.push(1000, b"hidden", &mut take).unwrap());
    assert!(!stream.push(13, &[], &mut take).unwrap());
    assert!(!stream.push(1000, b"visible <", &mut take).unwrap());
    assert!(stream.push(11, &[], &mut take).unwrap());
    assert_eq!(out, "visible <");
    assert!(matches!(
        TextStream::default().push(1000, b"\xf0<", &mut |_| true),
        Err(Error::Input(_))
    ));
    assert!(matches!(
        TextStream::default().push(1000, b"visible", &mut |_| false),
        Err(Error::Cancelled)
    ));
}
