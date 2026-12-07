// Regents Cloak (guest/pay/zz_cloak_prices.go): GET /cloak/prices handler
// overlaid into the mainnet daemon's zkapi package.
package zkapi

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"strings"
	"time"
)

// ModelPrice is one model's prompt/completion USD-per-token price from the provider catalog.
type ModelPrice struct {
	ID         string `json:"id"`
	Prompt     string `json:"prompt"`
	Completion string `json:"completion"`
}

var errModelsUnavailable = &Error{http.StatusBadGateway, "models_unavailable"}

// ModelPrices reads the provider's public model list (no model choice or credentials sent),
// retrying once on a fresh Tor circuit.
func (c *Client) ModelPrices(ctx context.Context) ([]ModelPrice, error) {
	for attempt := 0; attempt < 2; attempt++ {
		if prices, err := c.fetchModelPricesOnce(ctx); err == nil {
			return prices, nil
		}
		if ctx.Err() != nil {
			break
		}
	}
	return nil, errModelsUnavailable
}

func (c *Client) fetchModelPricesOnce(ctx context.Context) ([]ModelPrice, error) {
	ctx, cancel := context.WithTimeout(ctx, 25*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, c.config.InferenceBaseURL+"/models", nil)
	if err != nil {
		return nil, errModelsUnavailable
	}
	req.Header.Set("Accept", "application/json")
	res, err := c.inference.Do(req)
	if err != nil {
		return nil, errModelsUnavailable
	}
	defer res.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(res.Body, (16<<20)+1))
	var catalog struct {
		Data []struct {
			ID      string `json:"id"`
			Pricing struct {
				Prompt     string `json:"prompt"`
				Completion string `json:"completion"`
			} `json:"pricing"`
		} `json:"data"`
	}
	if err != nil || res.StatusCode != http.StatusOK || len(raw) > 16<<20 || json.Unmarshal(raw, &catalog) != nil || len(catalog.Data) == 0 {
		return nil, errModelsUnavailable
	}
	prices := make([]ModelPrice, 0, len(catalog.Data))
	for _, m := range catalog.Data {
		if m.ID == "" || strings.TrimSpace(m.ID) != m.ID {
			return nil, errModelsUnavailable
		}
		prices = append(prices, ModelPrice{m.ID, m.Pricing.Prompt, m.Pricing.Completion})
	}
	return prices, nil
}
