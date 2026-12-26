//! Replay a separately authenticated Starfish Beta checkpoint. Like upstream
//! node/src/lib.rs::Node::land, check the seven committed lists and both roots.
//! This verifies the transition data, not Ethereum consensus or a block proof.
use crate::{BOXES, DAI, LANDER, RELATION, WSTETH, address};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use tacit_block_v2::nf_tree::NfTree;
use tacit_block_v2::{
    BLOCK_WORDS, BlockOut, EXIT_LEN, MIGRATION_LEN, MIGRATION_TOTAL_LEN, Relation, State,
    chain_binding, list_hash, memo_hash,
};
use tacit_spend_v2::relation::{SpendRelation, word_of};
use tacit_wallet_v2::{Published, Wallet};

const PUBLISHED: &str = "0x48e8ae899223da1e5ce9475cb52ee864ebe68cc2f92e86ed0c97fe7af17be6e4";
const BAD_LOG: &str = "Invalid Starfish Published event.";
const LIST_ERROR: &str = "Starfish list or relation mismatch.";
const STATE_ERROR: &str = "Starfish replay does not match the checkpoint.";
type Word = [u8; 32];

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub chain_id: u64,
    pub lander: String,
    pub height: u64,
    pub state: String,
    pub frozen: bool,
    pub retired: bool,
    pub tac: String,
    pub switched_tac: String,
    pub caps: Option<Vec<String>>,
    pub ethereum_block: u64,
    pub block_hash: String,
    pub timestamp: u64,
    pub logs: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Value>,
}

pub struct WalletState {
    pub wallet: Wallet,
    pub snapshot: Snapshot,
    pub state: State,
    pub nfs: NfTree,
}

fn digest(text: &str) -> bool {
    text.len() == 66
        && text.starts_with("0x")
        && text[2..].bytes().any(|b| b != b'0')
        && text[2..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Snapshot {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.chain_id == 1
                && self.lander == LANDER
                && self.height <= 100_000
                && self.height == self.logs.len() as u64
                && self.ethereum_block > 0
                && (1..(1_u64 << 40)).contains(&self.timestamp)
                && digest(&self.block_hash)
                && digest(&self.state),
            "Invalid Starfish deployment or checkpoint."
        );
        address(&self.tac)?;
        address(&self.switched_tac)?;
        if let Some(caps) = &self.caps {
            ensure!(
                caps.len() == 4
                    && caps
                        .iter()
                        .all(|s| s.parse::<u64>().is_ok_and(|n| n.to_string() == *s)),
                "Invalid Starfish asset caps."
            );
        }
        Ok(())
    }
}

// ABI offsets and lengths are at most the size of one bounded event. Decode a
// u32 only after checking the entire high part, then use checked slice bounds.
fn size(data: &[u8], at: usize) -> Result<usize> {
    let word = data.get(at..at + 32).context(BAD_LOG)?;
    ensure!(word[..28] == [0; 28], BAD_LOG);
    Ok(u32::from_be_bytes(word[28..].try_into()?) as usize)
}

fn records<const N: usize>(data: &[u8]) -> Result<&[[u8; N]]> {
    let (items, tail) = data.as_chunks::<N>();
    ensure!(tail.is_empty(), BAD_LOG);
    Ok(items)
}

// TacitBlocksV2.Lists has nine dynamic members. Nullifiers, anchors and
// refunds count ABI words, the remaining six count bytes. Refuse overlapping
// tails, gaps, nonzero padding and trailing bytes.
fn lists(data: &[u8]) -> Result<[&[u8]; 9]> {
    let mut fields = [&[][..]; 9];
    let mut cursor = fields.len() * 32;
    for (i, field) in fields.iter_mut().enumerate() {
        ensure!(size(data, i * 32)? == cursor, BAD_LOG);
        let count = size(data, cursor)?;
        let stride = if matches!(i, 2 | 3 | 6) { 32 } else { 1 };
        let len = count.checked_mul(stride).context(BAD_LOG)?;
        let start = cursor + 32;
        let end = start.checked_add(len).context(BAD_LOG)?;
        *field = data.get(start..end).context(BAD_LOG)?;
        cursor = end.next_multiple_of(32);
        let padding = data.get(end..cursor).context(BAD_LOG)?;
        ensure!(padding.iter().all(|&b| b == 0), BAD_LOG);
    }
    ensure!(cursor == data.len(), BAD_LOG);
    Ok(fields)
}

fn outputs_hash(block: &Published) -> Word {
    let outputs: Vec<_> = block
        .leaves
        .iter()
        .zip(&block.memos)
        .map(|(leaf, memo)| [*leaf, memo_hash(memo)].concat())
        .collect();
    list_hash(1, &outputs)
}

fn decode(log: &Value, height: u64, roots: &BTreeSet<Word>) -> Result<(BlockOut, Published)> {
    let topics = log["topics"].as_array().context(BAD_LOG)?;
    let data = log["data"].as_str().context(BAD_LOG)?;
    ensure!(
        log["address"] == LANDER
            && log
                .get("removed")
                .is_none_or(|v| v.as_bool() == Some(false))
            && topics.len() == 2
            && topics[0] == PUBLISHED
            && topics[1] == format!("0x{height:064x}")
            && data.len() <= 2_097_152,
        BAD_LOG
    );
    let data = hex::decode(data.strip_prefix("0x").context(BAD_LOG)?).context(BAD_LOG)?;
    let offset = 96 + 32 * BLOCK_WORDS;
    ensure!(
        size(&data, 0)? == 64 && size(&data, 32)? == offset && size(&data, 64)? == 32 * BLOCK_WORDS,
        BAD_LOG
    );
    let out = BlockOut::decode(data.get(96..offset).context(BAD_LOG)?).context(BAD_LOG)?;
    let fields = lists(&data[offset..])?;
    let nullifiers = records::<32>(fields[2])?;
    let anchors = records::<32>(fields[3])?;
    let refunds = records::<32>(fields[6])?;
    let block = Published::from_lists(
        fields[0],
        fields[1],
        nullifiers,
        fields[4],
        Some(out.next_root),
    )
    .map_err(anyhow::Error::msg)?;
    ensure!(
        out.relation == SpendRelation::ID
            && outputs_hash(&block) == out.outputs_hash
            && list_hash(2, nullifiers) == out.nullifiers_hash
            && list_hash(3, anchors) == out.anchors_hash
            && list_hash(4, &block.deposits) == out.deposits_hash
            && list_hash(5, records::<EXIT_LEN>(fields[5])?) == out.exits_hash
            && list_hash(6, records::<MIGRATION_LEN>(fields[7])?) == out.migrations_hash
            && list_hash(7, records::<MIGRATION_TOTAL_LEN>(fields[8])?)
                == out.migration_totals_hash,
        LIST_ERROR
    );
    ensure!(
        refunds.len() == block.deposits.len()
            && refunds.iter().all(|r| r[..12] == [0; 12])
            && anchors.iter().all(|root| roots.contains(root))
            && block.leaves.iter().all(SpendRelation::canonical)
            && nullifiers.len() <= 45
            && nullifiers.windows(2).all(|pair| pair[0] < pair[1]),
        BAD_LOG
    );
    Ok((out, block))
}

impl WalletState {
    fn deployment(wallet: &Wallet, snapshot: &Snapshot) -> Result<()> {
        snapshot.validate()?;
        let lander = wallet.lander().context(STATE_ERROR)?;
        ensure!(
            wallet.chain == chain_binding(1, &lander.lander)
                && lander.chain_id == 1
                && lander.lander == address(LANDER)?
                && lander.tac == address(&snapshot.tac)?
                && lander.switched_tac == address(&snapshot.switched_tac)?
                && lander.dai == address(DAI)?
                && lander.wsteth == address(WSTETH)?
                && lander.boxes == address(BOXES)?
                && format!("0x{}", hex::encode(SpendRelation::ID)) == RELATION,
            STATE_ERROR
        );
        Ok(())
    }

    /// Consume both inputs. Failure discards the partial trees and wallet.
    pub fn scan(mut wallet: Wallet, snapshot: Snapshot) -> Result<Self> {
        Self::deployment(&wallet, &snapshot)?;
        ensure!(wallet.height() == 0, STATE_ERROR);
        let mut state = State::genesis::<SpendRelation>(wallet.chain);
        let mut nfs = NfTree::default();
        let mut roots = BTreeSet::new();
        for log in &snapshot.logs {
            let (out, block) = decode(log, wallet.height() + 1, &roots)?;
            ensure!(
                out.prev == state.digest()
                    && out.prev_root == state.notes.root
                    && out.time <= snapshot.timestamp
                    && out.queue_len >= state.queue_len,
                STATE_ERROR
            );
            state
                .notes
                .append::<SpendRelation>(&block.leaves)
                .map_err(anyhow::Error::msg)?;
            for nf in &block.nullifiers {
                // The tree includes a zero sentinel. Upstream insert assumes
                // a strictly positive, previously unseen key.
                ensure!(!nfs.by_value.contains_key(nf), BAD_LOG);
                nfs.insert(nf);
            }
            state.nf_root = nfs.root();
            state.nf_size = nfs.records.len() as u64;
            state.remember(state.notes.root);
            state.queue_len = out.queue_len;
            state.queue_hash = out.queue_hash;
            state.pools = out.pools;
            ensure!(
                state.digest() == out.next && state.notes.root == out.next_root,
                STATE_ERROR
            );
            roots.insert(out.next_root);
            wallet.scan(&block).map_err(anyhow::Error::msg)?;
        }
        let session = Self {
            wallet,
            snapshot,
            state,
            nfs,
        };
        session.checkpoint()?;
        Ok(session)
    }

    pub(crate) fn checkpoint(&self) -> Result<()> {
        Self::deployment(&self.wallet, &self.snapshot)?;
        ensure!(
            self.wallet.height() == self.snapshot.height
                && self.wallet.chain == self.state.chain
                && self.state.notes.root == word_of(&self.wallet.tree().root)
                && self.state.notes.len == self.wallet.tree().len
                && self.nfs.root() == self.state.nf_root
                && self.nfs.records.len() as u64 == self.state.nf_size
                && self.snapshot.state == format!("0x{}", hex::encode(self.state.digest())),
            STATE_ERROR
        );
        Ok(())
    }
}

#[cfg(test)]
pub(crate) use tests::fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tacit_wallet_v2::{Lander, Terms, seed_from_root};

    fn restored() -> Wallet {
        Wallet::at(
            &seed_from_root(&[42; 32]),
            &Lander {
                chain_id: 1,
                lander: address(LANDER).unwrap(),
                tac: [1; 20],
                switched_tac: [2; 20],
                dai: address(DAI).unwrap(),
                wsteth: address(WSTETH).unwrap(),
                boxes: address(BOXES).unwrap(),
                box_code_hash: [6; 32],
            },
        )
    }

    fn word(n: usize) -> Word {
        let mut bytes = [0; 32];
        bytes[24..].copy_from_slice(&(n as u64).to_be_bytes());
        bytes
    }

    fn event(block: Published, out: BlockOut) -> Value {
        let mut refund = [0; 32];
        refund[12..].fill(7);
        let fields = [
            block.leaves.concat(),
            block.memos.concat(),
            block.nullifiers.concat(),
            vec![],
            block.deposits.concat(),
            vec![],
            refund.repeat(block.deposits.len()),
            vec![],
            vec![],
        ];
        let mut data = [word(64), word(672), word(576)].concat();
        data.extend(out.encode());
        let mut tails = Vec::new();
        for (i, bytes) in fields.iter().enumerate() {
            data.extend(word(fields.len() * 32 + tails.len()));
            let stride = if matches!(i, 2 | 3 | 6) { 32 } else { 1 };
            tails.extend(word(bytes.len() / stride));
            tails.extend_from_slice(bytes);
            tails.resize(tails.len().next_multiple_of(32), 0);
        }
        data.extend(tails);
        json!({
            "address": LANDER,
            "topics": [PUBLISHED, format!("0x{:064x}", 1)],
            "data": format!("0x{}", hex::encode(data))
        })
    }

    // Real wallet-generated, locally checked deposit outputs in a synthetic
    // Published event. No network, funds, proof submission or RPC fixture.
    pub(crate) fn fixture(deposits: &[(u32, u64)]) -> WalletState {
        let wallet = restored();
        let mut state = State::genesis::<SpendRelation>(wallet.chain);
        let mut snapshot = Snapshot {
            chain_id: 1,
            lander: LANDER.to_owned(),
            height: 0,
            state: format!("0x{}", hex::encode(state.digest())),
            frozen: false,
            retired: false,
            tac: format!("0x{}", "01".repeat(20)),
            switched_tac: format!("0x{}", "02".repeat(20)),
            caps: Some(vec![u64::MAX.to_string(); 4]),
            ethereum_block: 26_645_809,
            block_hash: format!("0x{}", "ff".repeat(32)),
            timestamp: 1_800_000_000,
            logs: vec![],
            recovery: None,
        };
        if deposits.is_empty() {
            return WalletState::scan(wallet, snapshot).unwrap();
        }
        let prev = state.digest();
        let prev_root = state.notes.root;
        let mut block = Published::default();
        for (nonce, &(asset, amount)) in deposits.iter().enumerate() {
            let terms = Terms::of(&state, asset).unwrap();
            let draft = wallet
                .deposit(&terms, amount, amount, 0, nonce as u64, [7; 20])
                .unwrap();
            draft.check().unwrap();
            block.leaves.extend(draft.spend.out);
            block.memos.extend(draft.memos);
            block.nullifiers.extend(draft.spend.spent_keys());
            block.deposits.push(draft.deposit.unwrap().record());
            let pool = &mut state.pools[asset as usize - 1];
            pool.pool += amount;
            pool.shares += amount;
        }
        block.nullifiers.sort_unstable();
        let mut tree = NfTree::default();
        for key in &block.nullifiers {
            tree.insert(key);
        }
        state.nf_root = tree.root();
        state.nf_size = tree.records.len() as u64;
        state.notes.append::<SpendRelation>(&block.leaves).unwrap();
        state.remember(state.notes.root);
        let out = BlockOut {
            prev,
            next: state.digest(),
            prev_root,
            next_root: state.notes.root,
            outputs_hash: outputs_hash(&block),
            nullifiers_hash: list_hash(2, &block.nullifiers),
            anchors_hash: list_hash::<Word>(3, &[]),
            deposits_hash: list_hash(4, &block.deposits),
            exits_hash: list_hash::<Word>(5, &[]),
            relation: SpendRelation::ID,
            queue_len: 0,
            queue_hash: [0; 32],
            skipped: 0,
            time: snapshot.timestamp,
            fee_to: [0; 20],
            pools: state.pools,
            migrations_hash: list_hash::<Word>(6, &[]),
            migration_totals_hash: list_hash::<Word>(7, &[]),
            caps: [u64::MAX; 4],
        };
        snapshot.logs.push(event(block, out));
        snapshot.height = 1;
        snapshot.state = format!("0x{}", hex::encode(state.digest()));
        WalletState::scan(restored(), snapshot).unwrap()
    }

    #[test]
    fn restored_root_replays_the_same_state_as_the_pinned_wasm_wallet() {
        assert_eq!(
            fixture(&[]).snapshot.state,
            "0x1acf5da2f19989ae3af8854d45370fbfc9e5acd7cc249c30c7b5acebe4a362a4"
        );
        let session = fixture(&[(1, 100_000_000)]);
        assert_eq!(
            session.snapshot.state,
            "0xa9b2bf2b4ec9d7ca572bf1852e8c597b2e8756bdc8ff0ed12f010be53942de87"
        );
        assert_eq!(session.wallet.balance(1), 100_000_000);
        assert_eq!(session.state.nf_size, 2);
        let restored = WalletState::scan(restored(), session.snapshot).unwrap();
        assert_eq!(restored.wallet.notes(), session.wallet.notes());
    }

    #[test]
    fn malformed_abi_and_changed_lists_are_rejected_without_partial_state() {
        let snapshot = fixture(&[(2, 300_000_000)]).snapshot;
        let data = hex::decode(&snapshot.logs[0]["data"].as_str().unwrap()[2..]).unwrap();
        // Head offsets, previous state, previous root, relation, all seven
        // hashes, tuple offsets, a leaf, a memo and an impossible array length.
        for offset in [
            0, 63, 96, 160, 224, 256, 288, 320, 352, 384, 576, 608, 672, 992, 1088, 3392,
        ] {
            let mut bad = snapshot.clone();
            let mut bytes = data.clone();
            bytes[offset] ^= 1;
            bad.logs[0]["data"] = json!(format!("0x{}", hex::encode(bytes)));
            assert!(WalletState::scan(restored(), bad).is_err());
        }
        let mut changed = snapshot.clone();
        changed.logs[0]["removed"] = json!(true);
        assert!(WalletState::scan(restored(), changed).is_err());
        let mut repeated = snapshot.clone();
        repeated.logs.push(snapshot.logs[0].clone());
        repeated.height += 1;
        assert!(WalletState::scan(restored(), repeated).is_err());
        let mut wrong = snapshot.clone();
        wrong.state = wrong.block_hash.clone();
        assert!(WalletState::scan(restored(), wrong).is_err());
        let mut foreign = snapshot;
        foreign.chain_id = 2;
        assert!(WalletState::scan(restored(), foreign).is_err());
    }
}
