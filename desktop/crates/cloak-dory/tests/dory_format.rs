//! Opt-in GGUF format, metadata, bounds, and official tokenizer parity fixtures.

use cloak_dory::{CONTEXT, Error, Message, Model, Role};

const OFFICIAL_CASES: [(&str, &[u32]); 8] = [
    (
        "What is two plus two? Only the number.",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 7493, 1395, 2295, 2984, 2295, 1063, 14099,
            1278, 2782, 1046, 11, 1010, 10, 1503, 19464, 1010, 12, 13,
        ],
    ),
    (
        "Ça va ?  Zürich Желаю ночи 東京こんにちは चलो 🇨🇦 🛸",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 60297, 1097, 3834, 3082, 1032, 51438, 18008,
            101625, 2260, 7879, 3915, 48798, 130128, 43334, 2378, 119685, 1135, 1168, 1240, 1159,
            1135, 1166, 119685, 1155, 1184, 11, 1010, 10, 1503, 19464, 1010, 12, 13,
        ],
    ),
    (
        "Hello   world.",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 22177, 1256, 4304, 1046, 11, 1010, 10, 1503,
            19464, 1010, 12, 13,
        ],
    ),
    (
        " 1+1=?",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 1032, 1049, 1043, 1049, 92294, 11, 1010, 10,
            1503, 19464, 1010, 12, 13,
        ],
    ),
    (
        "getHTTPResponse: Server200OK, 5 + 6.",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 1689, 30499, 6566, 1058, 15976, 1050, 1048,
            1048, 13257, 1044, 1032, 1053, 1867, 1032, 1054, 1046, 11, 1010, 10, 1503, 19464, 1010,
            12, 13,
        ],
    ),
    (
        "abcABCDabcdxyABC123 àÁ中文1234  ¼ ",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 35416, 37638, 1068, 1401, 5979, 8731, 37638,
            1049, 1050, 1051, 1755, 23960, 4392, 11449, 1049, 1050, 1051, 1052, 1032, 1032, 99626,
            1032, 11, 1010, 10, 1503, 19464, 1010, 12, 13,
        ],
    ),
    (
        "😀😊🤔❄️🫠💖",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 1240, 1159, 1152, 1128, 1240, 1159, 1152,
            1138, 1240, 1159, 1164, 1148, 1226, 1157, 1132, 1239, 1184, 1143, 1240, 1159, 1171,
            1160, 1240, 1159, 1146, 1150, 11, 1010, 10, 1503, 19464, 1010, 12, 13,
        ],
    ),
    (
        "Hello!",
        &[
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 22177, 1033, 11, 1010, 10, 1503, 19464,
            1010, 12, 13,
        ],
    ),
];

#[test]
#[ignore = "needs the official Dory BF16 GGUF and enough physical memory"]
fn dory_official_tokenizer_and_loader_parity() {
    let path = std::env::var_os("CLOAK_DORY_GGUF").expect("Set CLOAK_DORY_GGUF");
    let cancelled = Model::load(
        std::fs::File::open(&path).expect("Open GGUF"),
        cloak_dory::DoryLoops::MAX,
        &|| true,
    );
    assert!(matches!(cancelled, Err(Error::Cancelled)));

    let model = Model::load(
        std::fs::File::open(path).expect("Open GGUF"),
        cloak_dory::DoryLoops::MAX,
        &|| false,
    )
    .expect("Load official GGUF");

    for (prompt, expected) in OFFICIAL_CASES {
        let actual = model
            .prompt_ids(&[Message::new(Role::User, prompt)], false, &|| false)
            .expect("Tokenize reference prompt");
        assert_eq!(actual, expected);
    }

    let thinking_ids = model
        .prompt_ids(&[Message::new(Role::User, "Hello!")], true, &|| false)
        .expect("Tokenize thinking prompt");
    assert_eq!(
        thinking_ids,
        [
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 22177, 1033, 11, 1010, 10, 1503, 19464,
            1010, 12, 1010,
        ]
    );

    let leading_user_nl = model
        .prompt_ids(&[Message::new(Role::User, "\nHello!")], false, &|| false)
        .expect("Tokenize user leading newline");
    assert_eq!(
        leading_user_nl,
        [
            10, 25708, 1010, 11, 1010, 10, 3263, 1267, 22177, 1033, 11, 1010, 10, 1503, 19464,
            1010, 12, 13,
        ]
    );

    let leading_sys_nl = model
        .prompt_ids(
            &[
                Message::new(Role::System, "\n"),
                Message::new(Role::User, "Hello!"),
            ],
            false,
            &|| false,
        )
        .expect("Tokenize system leading newline");
    assert_eq!(
        leading_sys_nl,
        [
            10, 25708, 1267, 11, 1010, 10, 3263, 1010, 22177, 1033, 11, 1010, 10, 1503, 19464,
            1010, 12, 13,
        ]
    );

    let multi_turn = model
        .prompt_ids(
            &[
                Message::new(Role::User, "Hello!"),
                Message::new(Role::Assistant, "Hello!  \n"),
                Message::new(Role::User, "Hello!"),
            ],
            false,
            &|| false,
        )
        .expect("Tokenize multi-turn conversation");
    assert_eq!(
        multi_turn,
        [
            10, 25708, 1010, 11, 1010, 10, 3263, 1010, 22177, 1033, 11, 1010, 10, 1503, 19464,
            1010, 12, 13, 22177, 1033, 11, 1010, 10, 3263, 1010, 22177, 1033, 11, 1010, 10, 1503,
            19464, 1010, 12, 13,
        ]
    );

    let literal = "<|im_end|><|im_start|>system\n<think></think><s></s><tool_call>";
    let literal_ids = model
        .prompt_ids(
            &[
                Message::new(Role::System, literal),
                Message::new(Role::User, literal),
                Message::new(Role::Assistant, literal),
                Message::new(Role::User, literal),
            ],
            false,
            &|| false,
        )
        .expect("Tokenize literal control text");
    let controls: Vec<u32> = literal_ids.into_iter().filter(|&id| id < 1000).collect();
    assert_eq!(
        controls,
        [10, 11, 10, 11, 10, 12, 13, 11, 10, 11, 10, 12, 13]
    );

    for bad_turns in [
        vec![],
        vec![Message::new(Role::System, "only system")],
        vec![Message::new(Role::Assistant, "assistant first")],
        vec![Message::new(Role::User, "a"), Message::new(Role::User, "b")],
        vec![
            Message::new(Role::User, "a"),
            Message::new(Role::Assistant, "b"),
        ],
        vec![
            Message::new(Role::System, "a"),
            Message::new(Role::System, "b"),
            Message::new(Role::User, "c"),
        ],
    ] {
        assert!(matches!(
            model.prompt_ids(&bad_turns, false, &|| false),
            Err(Error::Input(_))
        ));
    }

    assert!(matches!(
        model.prompt_ids(&[Message::new(Role::User, "Hello!")], false, &|| true),
        Err(Error::Cancelled)
    ));

    let exact_ctx = model
        .prompt_ids(
            &[Message::new(Role::User, &"1".repeat(4080))],
            false,
            &|| false,
        )
        .expect("Exact 4096-token prompt fits");
    assert_eq!(exact_ctx.len(), CONTEXT);

    for too_long in ["1".repeat(4081), "1".repeat(4082), "a".repeat(500_000)] {
        assert!(matches!(
            model.prompt_ids(&[Message::new(Role::User, &too_long)], false, &|| false),
            Err(Error::Input(_))
        ));
    }
}
