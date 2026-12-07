// Regents Cloak (guest/pay/zz_cloak_chain.go): chain read for cloak-pay's V frame
// and read-only withdrawal fee estimation, overlaid into zkapi.
package zkapi

import (
	"context"
	"encoding/hex"
	"errors"
	"math/big"
	"strconv"
	"strings"

	"github.com/ethereum/go-ethereum/crypto"
)

var (
	chainPaused       = "0x" + hex.EncodeToString(crypto.Keccak256([]byte("paused()"))[:4])
	chainNotes        = "0x" + hex.EncodeToString(crypto.Keccak256([]byte("notes(uint32)"))[:4])
	chainNoteStatuses = []string{"uninitialized", "active", "pending_withdrawal", "closed"}
)

type ChainView struct {
	Block      uint64     `json:"block"`
	Time       uint64     `json:"time"`
	Paused     bool       `json:"paused"`
	BalanceWei string     `json:"balance_wei"`
	Note       *ChainNote `json:"note,omitempty"`
}

type ChainNote struct {
	Status   string `json:"status"`
	ExpiryTs uint64 `json:"expiry_ts"`
}

type WithdrawalFeeEstimate struct {
	BalanceWei     string `json:"balance_wei"`
	GasLimit       uint64 `json:"gas_limit"`
	ExpectedFeeWei string `json:"expected_fee_wei"`
	RequiredFeeWei string `json:"required_fee_wei"`
	FeeReserveWei  string `json:"fee_reserve_wei"`
	ShortfallWei   string `json:"shortfall_wei"`
}

// Conservative padded gas ceiling for Groth16 BN254 + 32-level Merkle mutualClose.
const withdrawalPreviewGasLimit uint64 = 600_000

func (h *FundingHandler) prepareChainRead(ctx context.Context) (fundingConfig, string, error) {
	config, err := h.config(ctx)
	if err != nil {
		return fundingConfig{}, "", err
	}
	if err := h.assertAddressChain(ctx, config); err != nil {
		return fundingConfig{}, "", err
	}
	h.mu.Lock()
	record, err := h.loadAddress(config)
	h.mu.Unlock()
	if err != nil {
		return fundingConfig{}, "", err
	}
	return config, record.Address, nil
}

func (h *FundingHandler) readChainNote(ctx context.Context, config fundingConfig, noteID uint32, block string) (*ChainNote, error) {
	var encoded string
	data := chainNotes + addressABIWord(strconv.FormatUint(uint64(noteID), 16))
	if err := h.addressRPC(ctx, config, "eth_call", []any{map[string]string{"to": config.Contract, "data": data}, block}, &encoded); err != nil {
		return nil, err
	}
	return chainNote(encoded)
}

// ReadChain reads block/time, paused(), funding balance, and optional note at one pinned block.
func (h *FundingHandler) ReadChain(ctx context.Context, note *uint32) (ChainView, error) {
	config, address, err := h.prepareChainRead(ctx)
	if err != nil {
		return ChainView{}, err
	}
	var latest struct {
		Number    string `json:"number"`
		Timestamp string `json:"timestamp"`
	}
	if err := h.addressRPC(ctx, config, "eth_getBlockByNumber", []any{"latest", false}, &latest); err != nil {
		return ChainView{}, err
	}
	number, err := addressHexUint(latest.Number)
	if err != nil || !number.IsUint64() {
		return ChainView{}, errors.New("invalid latest block")
	}
	timestamp, err := addressHexUint(latest.Timestamp)
	if err != nil || !timestamp.IsUint64() {
		return ChainView{}, errors.New("invalid latest block")
	}
	block := "0x" + number.Text(16)
	paused, err := h.addressUintCall(ctx, config, config.Contract, chainPaused, block)
	if err != nil {
		return ChainView{}, err
	}
	if paused.Cmp(big.NewInt(1)) > 0 {
		return ChainView{}, errors.New("invalid vault pause state")
	}
	balance, err := h.addressQuantity(ctx, config, "eth_getBalance", []any{address, block})
	if err != nil {
		return ChainView{}, err
	}
	view := ChainView{Block: number.Uint64(), Time: timestamp.Uint64(), Paused: paused.Sign() == 1, BalanceWei: balance.String()}
	if note != nil {
		if view.Note, err = h.readChainNote(ctx, config, *note, block); err != nil {
			return ChainView{}, err
		}
	}
	return view, nil
}

// chainNote decodes notes(noteId)'s 4 words: commitment, deposit, expiry (uint64), status (uint8).
func chainNote(encoded string) (*ChainNote, error) {
	digits, prefixed := strings.CutPrefix(encoded, "0x")
	raw, err := hex.DecodeString(digits)
	if !prefixed || err != nil || len(raw) != 4*32 {
		return nil, errors.New("invalid vault note")
	}
	expiry, status := new(big.Int).SetBytes(raw[64:96]), new(big.Int).SetBytes(raw[96:128])
	if !expiry.IsUint64() || !status.IsInt64() || status.Int64() >= int64(len(chainNoteStatuses)) {
		return nil, errors.New("invalid vault note")
	}
	return &ChainNote{Status: chainNoteStatuses[status.Int64()], ExpiryTs: expiry.Uint64()}, nil
}

// isClosedNoteOnChain checks notes(noteId) at "latest" without acquiring h.mu.
func (h *FundingHandler) isClosedNoteOnChain(ctx context.Context, config fundingConfig, noteID uint32) bool {
	note, err := h.readChainNote(ctx, config, noteID, "latest")
	return err == nil && note != nil && note.Status == "closed"
}

// EstimateWithdrawalFee reads live Ethereum fees and pending ETH balance without mutating state.
func (h *FundingHandler) EstimateWithdrawalFee(ctx context.Context) (WithdrawalFeeEstimate, error) {
	config, address, err := h.prepareChainRead(ctx)
	if err != nil {
		return WithdrawalFeeEstimate{}, err
	}
	fees, err := h.addressLowFees(ctx, config, withdrawalPreviewGasLimit)
	if err != nil {
		return WithdrawalFeeEstimate{}, err
	}
	balance, err := h.addressQuantity(ctx, config, "eth_getBalance", []any{address, "pending"})
	if err != nil {
		return WithdrawalFeeEstimate{}, err
	}
	gasInt := new(big.Int).SetUint64(withdrawalPreviewGasLimit)
	reserve := new(big.Int).Mul(gasInt, fees.Max)
	return WithdrawalFeeEstimate{
		BalanceWei:     balance.String(),
		GasLimit:       withdrawalPreviewGasLimit,
		ExpectedFeeWei: new(big.Int).Mul(gasInt, fees.Expected).String(),
		RequiredFeeWei: new(big.Int).Mul(gasInt, fees.Minimum).String(),
		FeeReserveWei:  reserve.String(),
		ShortfallWei:   positiveDifference(reserve, balance).String(),
	}, nil
}
