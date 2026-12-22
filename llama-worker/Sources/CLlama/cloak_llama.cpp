// The llama worker's use of llama.cpp. No inference code of its own: the
// model, the Metal kernels, the chat template, the samplers and the parser
// that takes an answer apart from its thinking are all llama.cpp's. Every setting that could change a result or the memory a
// request takes is written out below, and nothing falls back to another.

#include "cloak_llama.h"

#include "chat.h"
#include "common.h"
#include "sampling.h"
#include "ggml-backend.h"
#include "gguf.h"
#include "llama-cpp.h"
#include "log.h"
#include "mtmd.h"
#include "mtmd-helper.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <map>
#include <memory>
#include <string>
#include <vector>
#ifdef __APPLE__
#include <sys/sysctl.h>
#endif

extern char ** environ;

template <typename T, void (*FreeFn)(T *)>
struct c_deleter {
    void operator()(T * p) const { FreeFn(p); }
};
using mtmd_context_ptr      = std::unique_ptr<mtmd_context, c_deleter<mtmd_context, mtmd_free>>;
using mtmd_bitmap_ptr       = std::unique_ptr<mtmd_bitmap, c_deleter<mtmd_bitmap, mtmd_bitmap_free>>;
using mtmd_input_chunks_ptr = std::unique_ptr<mtmd_input_chunks, c_deleter<mtmd_input_chunks, mtmd_input_chunks_free>>;

struct cloak_engine {
    llama_model_ptr           model;
    mtmd_context_ptr          mtmd; // lazily loaded only during multimodal prefill and freed immediately after
    std::string               mmproj_path;
    ggml_backend_dev_t        metal_dev = nullptr;
    std::string               media_marker;
    llama_adapter_lora *      lora  = nullptr;
    float                     lora_scale = 1.0f;
    const llama_vocab *       vocab = nullptr;
    common_chat_templates_ptr templates;
    std::map<std::string, std::string> template_settings;
    bool                      enable_thinking = true;
    std::atomic<bool>         cancelled{false};
    // Cached static system-prompt prefix snapshot for rewrite acceleration
    // (contains strictly zero user tokens; restored into each rewrite's fresh
    // isolated context via llama_state_seq_set_data).
    std::string               cached_system;
    std::vector<llama_token>  cached_prefix;
    std::vector<uint8_t>      cached_prefix_state;

    ~cloak_engine() {
        mtmd.reset();
        if (lora) {
            llama_adapter_lora_free(lora);
            lora = nullptr;
        }
    }
};

namespace {

// The prompt goes to the model in chunks of this many tokens, with a check
// for a cancel between them; it is also the physical batch.
constexpr uint32_t prompt_chunk = 512;

// Set only while the model loads, before any request exists.
std::atomic<bool> loading{false};

// llama.cpp's own log stays out of the worker's: it can quote prompt text.
// While the model loads its errors go to standard error, to say why a load
// failed; nothing else is ever written.
void on_log(ggml_log_level level, const char * text, void *) {
    if (loading && level == GGML_LOG_LEVEL_ERROR) {
        fputs(text, stderr);
    }
}

// Returns true on macOS versions strictly below 26.0 (macOS 14/15), where
// llama.cpp Metal BF16 shader compilation can crash (ggml-org/llama.cpp#31272).
bool is_macos_below_26() {
#ifdef __APPLE__
    char ver[64] = {};
    size_t len = sizeof(ver) - 1;
    if (sysctlbyname("kern.osproductversion", ver, &len, nullptr, 0) == 0 && ver[0] != '\0') {
        const long major = std::strtol(ver, nullptr, 10);
        return major > 0 && major < 26;
    }
#endif
    return false;
}

// llama.cpp reads settings from GGML_* and LLAMA_* environment variables
// (fusion, graph reuse, Metal residency and more). The worker clears them so
// only pinned settings apply, while honoring explicit allowlisted Metal crash
// guards and automatically protecting macOS < 26.0 against Metal BF16 crashes.
void configure_metal_environment() {
    const char * req_no_res = std::getenv("GGML_METAL_NO_RESIDENCY");
    const char * req_bf16_dis = std::getenv("GGML_METAL_BF16_DISABLE");
    const bool keep_no_residency = !req_no_res || std::strcmp(req_no_res, "0") != 0;
    const bool disable_bf16 = (req_bf16_dis && std::strcmp(req_bf16_dis, "1") == 0)
        || ((!req_bf16_dis || std::strcmp(req_bf16_dis, "0") != 0) && is_macos_below_26());

    std::vector<std::string> names;
    for (char ** entry = environ; *entry; ++entry) {
        const std::string text = *entry;
        if (text.rfind("GGML_", 0) == 0 || text.rfind("LLAMA_", 0) == 0) {
            names.push_back(text.substr(0, text.find('=')));
        }
    }
    for (const auto & name : names) {
        unsetenv(name.c_str());
    }
    if (keep_no_residency) {
        setenv("GGML_METAL_NO_RESIDENCY", "1", 1);
    }
    if (disable_bf16) {
        setenv("GGML_METAL_BF16_DISABLE", "1", 1);
    }
}

ggml_backend_dev_t metal_device() {
    return ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_GPU);
}

bool model_uses_engram_lazy_mmap(const char * model_path) {
    if (!model_path || model_path[0] == '\0') { return false; }
    gguf_context * ctx = gguf_init_from_file(model_path, { /* no_alloc = */ true, /* ctx = */ nullptr });
    if (!ctx) { return false; }
    bool uses_engram = gguf_find_key(ctx, "engram.pad_token_id") >= 0
        || gguf_find_key(ctx, "deepseek41.engram.pad_token_id") >= 0;
    if (!uses_engram) {
        const int64_t arch_key = gguf_find_key(ctx, "general.architecture");
        if (arch_key >= 0 && gguf_get_kv_type(ctx, arch_key) == GGUF_TYPE_STRING) {
            const char * arch = gguf_get_val_str(ctx, arch_key);
            if (arch) {
                const std::string arch_str(arch);
                uses_engram = arch_str == "deepseek41"
                    || gguf_find_key(ctx, (arch_str + ".engram.pad_token_id").c_str()) >= 0;
            }
        }
    }
    gguf_free(ctx);
    return uses_engram;
}

llama_model_params model_params(ggml_backend_dev_t * devices, bool load_mtp = false, bool engram_lazy_mmap = false) {
    llama_model_params params = llama_model_default_params();
    static const llama_model_tensor_buft_override engram_cpu_overrides[] = {
        {"^per_layer_token_embd\\.weight$", ggml_backend_cpu_buffer_type()},
        {nullptr, nullptr},
    };
    params.devices               = devices;                // Metal, and nothing else
    params.tensor_buft_overrides = engram_lazy_mmap ? engram_cpu_overrides : nullptr;
    params.n_gpu_layers          = -1;                     // every layer on the GPU
    params.split_mode            = LLAMA_SPLIT_MODE_NONE;  // one GPU
    params.main_gpu              = 0;
    params.tensor_split          = nullptr;
    params.load_mode             = LLAMA_LOAD_MODE_MMAP;   // clean file-backed mmap pages (verified read-only pin)
    params.lazy_mode             = LLAMA_LAZY_MODE_ON;     // fault tensors on demand to cut dirty physical footprint
    params.progress_callback     = nullptr;
    params.kv_overrides          = nullptr;
    params.vocab_only            = false;
    params.check_tensors         = false;                  // the file's sha256 was checked against the pin
    params.use_extra_bufts       = false;                  // no CPU weight repacking
    params.no_host               = false;
    params.no_alloc              = false;
    params.load_mtp              = load_mtp;               // enable multi-token prediction head when requested & supported
    return params;
}

bool abort_requested(void * data) {
    return static_cast<const std::atomic<bool> *>(data)->load(std::memory_order_relaxed);
}

llama_context_params context_params(uint32_t n_ctx, cloak_engine * engine, uint32_t batch_size = prompt_chunk) {
    llama_context_params params = llama_context_default_params();
    params.n_ctx                 = n_ctx;
    params.n_batch               = batch_size;
    params.n_ubatch              = batch_size;
    params.n_seq_max             = 1;
    params.n_rs_seq              = 0;                          // no recurrent-state snapshots
    params.n_outputs_max         = 1;                          // logits only for the last token of each step
    params.n_outputs_max_per_seq = 1;
    params.n_threads             = 4;
    params.n_threads_batch       = 4;
    params.ctx_type              = LLAMA_CONTEXT_TYPE_DEFAULT;
    params.rope_scaling_type     = LLAMA_ROPE_SCALING_TYPE_UNSPECIFIED; // the model's own
    params.pooling_type          = LLAMA_POOLING_TYPE_NONE;
    params.attention_type        = LLAMA_ATTENTION_TYPE_UNSPECIFIED;    // the model's own (causal)
    params.flash_attn_type       = LLAMA_FLASH_ATTN_TYPE_ENABLED;
    params.rope_freq_base        = 0.0f;                       // the model's own
    params.rope_freq_scale       = 0.0f;                       // the model's own
    params.yarn_ext_factor       = -1.0f;                      // the model's own
    params.cb_eval               = nullptr;
    params.cb_eval_user_data     = nullptr;
    params.type_k                = GGML_TYPE_Q8_0;         // quantized KV cache halves attention RAM with FlashAttention
    params.type_v                = GGML_TYPE_Q8_0;
    params.moe_cache_size        = 0;
    params.abort_callback        = engine ? abort_requested : nullptr;
    params.abort_callback_data   = engine ? &engine->cancelled : nullptr;
    params.embeddings            = false;
    params.offload_kqv           = true;                       // the attention cache on the GPU
    params.no_perf               = true;
    params.op_offload            = true;
    params.swa_full              = false;                      // sliding-window layers keep only their window
    params.kv_unified            = true;                       // unified KV buffer for multi-slot & prefix reuse
    params.samplers              = nullptr;
    params.n_samplers            = 0;
    params.ctx_other             = nullptr;
    return params;
}

// Per-engine random marker matching llama-server's `<__media_<32hex>__>` format
// (also recognized by common/parsers/inkling.cpp's inkling_split_media) so
// literal user prompt text can never collide with or spoof media slots.
std::string make_media_marker() {
    uint8_t bytes[16];
    arc4random_buf(bytes, sizeof(bytes));
    static constexpr char hex[] = "0123456789abcdef";
    std::string out = "<__media_";
    out.reserve(out.size() + 32 + 3);
    for (uint8_t b : bytes) {
        out.push_back(hex[b >> 4]);
        out.push_back(hex[b & 0x0f]);
    }
    out += "__>";
    return out;
}

bool is_valid_reasoning_effort(const char * effort) {
    if (!effort || effort[0] == '\0') {
        return false;
    }
    for (const char * allowed : {"none", "minimal", "low", "medium", "high", "xhigh", "max"}) {
        if (std::strcmp(effort, allowed) == 0) {
            return true;
        }
    }
    return false;
}

common_chat_msg message(const char * role, const char * content) {
    common_chat_msg msg;
    msg.role    = role;
    msg.content = content;
    return msg;
}

std::string serialize_tool_calls_json(const std::vector<common_chat_tool_call> & calls) {
    if (calls.empty()) {
        return {};
    }
    common_json arr = common_json::array();
    for (size_t i = 0; i < calls.size(); ++i) {
        const auto & tc = calls[i];
        const std::string id = tc.id.empty() ? ("call_" + std::to_string(i)) : tc.id;
        common_json fn = common_json::object();
        fn["name"] = tc.name;
        fn["arguments"] = tc.arguments;
        common_json obj = common_json::object();
        obj["id"] = id;
        obj["type"] = "function";
        obj["function"] = std::move(fn);
        arr.push_back(std::move(obj));
    }
    return arr.dump_safe();
}

// What the model's chat template is given: the messages, a turn for the
// model to answer, the pinned settings, and how a reply's thinking is told
// apart from its answer when it is parsed.
common_chat_templates_inputs template_inputs(const cloak_engine & engine, std::vector<common_chat_msg> messages,
                                             common_reasoning_format reasoning,
                                             const char * reasoning_effort = nullptr,
                                             const char * tools_json = nullptr) {
    common_chat_templates_inputs inputs;
    inputs.messages              = std::move(messages);
    inputs.use_jinja             = true;
    inputs.add_generation_prompt = true;
    inputs.reasoning_format      = reasoning;
    inputs.chat_template_kwargs  = engine.template_settings;
    if (is_valid_reasoning_effort(reasoning_effort)) {
        inputs.chat_template_kwargs["reasoning_effort"] = std::string("\"") + reasoning_effort + "\"";
    }
    if (tools_json && tools_json[0] != '\0') {
        inputs.tools               = common_chat_tools_parse_oaicompat(common_json::parse(tools_json));
        inputs.tool_choice         = COMMON_CHAT_TOOL_CHOICE_AUTO;
        inputs.parallel_tool_calls = false;
    }
    inputs.enable_thinking       = engine.enable_thinking;
    return inputs;
}

// A rendered prompt tokenized as llama-server tokenizes a chat prompt: the
// vocabulary's own start token added, and special tokens in the text read as
// special tokens.
std::vector<llama_token> tokenize(const cloak_engine & engine, const std::string & prompt) {
    return common_tokenize(engine.vocab, prompt, /* add_special */ true, /* parse_special */ true);
}

// The model's chat template over the messages, rendered by common/chat. A
// rewrite's reply is never parsed: the reply grammar decides its shape.
std::vector<llama_token> prompt_tokens(const cloak_engine & engine, std::vector<common_chat_msg> messages) {
    const common_chat_params params = common_chat_templates_apply(
        engine.templates.get(), template_inputs(engine, std::move(messages), COMMON_REASONING_FORMAT_NONE));
    return tokenize(engine, params.prompt.str());
}

// Greedy's own choice when the grammar allows it; otherwise greedy over the
// tokens the grammar allows, never over a token it masks. This is
// llama.cpp's own rejection sampling (common_sampler_sample): the same token
// as masking first, without masking the whole vocabulary at every step.
// LLAMA_TOKEN_NULL when the grammar allows no token at all.
llama_token allowed(llama_sampler * grammar, llama_sampler * greedy, llama_context * context, const llama_vocab * vocab,
                    llama_token token) {
    llama_token_data       one      = {token, 1.0f, 0.0f};
    llama_token_data_array just_one = {&one, 1, -1, false};
    llama_sampler_apply(grammar, &just_one);
    if (one.logit != -INFINITY) {
        return token;
    }
    const float *                 logits = llama_get_logits_ith(context, -1);
    std::vector<llama_token_data> candidates(llama_vocab_n_tokens(vocab));
    for (llama_token id = 0; id < static_cast<llama_token>(candidates.size()); ++id) {
        candidates[id] = {id, logits[id], 0.0f};
    }
    llama_token_data_array all = {candidates.data(), candidates.size(), -1, false};
    llama_sampler_apply(grammar, &all);
    llama_sampler_apply(greedy, &all);
    return all.data[all.selected].logit == -INFINITY ? LLAMA_TOKEN_NULL : all.data[all.selected].id;
}

// Feeds the model tokens at the positions after everything it has read, and
// asks for its prediction after the last of them.
class reader {
  public:
    explicit reader(llama_context * context, llama_pos start_pos = 0)
        : context_(context), batch_(llama_batch_ext_init(context)), position_(start_pos) {}

    // Zero, or llama.cpp's code.
    int32_t read(const llama_token * tokens, int32_t count) {
        llama_batch_ext_clear(batch_.get());
        for (int32_t i = 0; i < count; ++i, ++position_) {
            const int32_t at = llama_batch_ext_add_token(batch_.get(), 0, tokens[i]);
            if (at < 0) {
                return at;
            }
            llama_batch_ext_set_pos(batch_.get(), at, &position_);
        }
        llama_batch_ext_set_output_logits(batch_.get(), count - 1, true);
        return llama_process(context_, LLAMA_PROCESS_TYPE_DECODE, batch_.get());
    }

  private:
    llama_context *     context_;
    llama_batch_ext_ptr batch_;
    llama_pos           position_ = 0;
};

cloak_result failed(cloak_result result, const char * step, int32_t code) {
    result.finish      = CLOAK_FINISH_FAILED;
    result.failed_step = step;
    result.failed_code = code;
    return result;
}

cloak_result cancelled(cloak_result result) {
    result.finish = CLOAK_FINISH_CANCELLED;
    return result;
}

cloak_result fail_or_cancel(const cloak_engine & engine, cloak_result result, const char * step, int32_t code) {
    return engine.cancelled ? cancelled(result) : failed(result, step, code);
}

// Reads `tokens[from..to)` in chunks, checking cancel before each chunk and
// treating an abort_callback interruption cleanly as CLOAK_FINISH_CANCELLED.
bool read_range(const cloak_engine & engine, reader & model, const std::vector<llama_token> & tokens,
                size_t from, size_t to, cloak_result & result) {
    for (size_t at = from; at < to; at += prompt_chunk) {
        if (engine.cancelled) {
            result = cancelled(result);
            return false;
        }
        const auto n = static_cast<int32_t>(std::min<size_t>(prompt_chunk, to - at));
        if (const int32_t code = model.read(tokens.data() + at, n)) {
            result = fail_or_cancel(engine, result, "prompt", code);
            return false;
        }
    }
    return true;
}

// Reads the whole prompt in chunks, with a check for a cancel before each.
// False when a cancel or llama.cpp stopped it, with `result` saying which.
bool read_prompt(const cloak_engine & engine, reader & model, const std::vector<llama_token> & prompt,
                 cloak_result & result) {
    return read_range(engine, model, prompt, 0, prompt.size(), result);
}

// Computes the exact token prefix invariant across different user messages for
// `system` (strictly BOS + system message + template role header, zero user
// tokens) so it can be snapshotted and reused safely across rewrites.
std::vector<llama_token> system_prefix_tokens(const cloak_engine & engine, const char * system) {
    const auto a = prompt_tokens(engine, {message("system", system), message("user", "A")});
    const auto b = prompt_tokens(engine, {message("system", system), message("user", "B")});
    const size_t limit = std::min(a.size(), b.size());
    size_t common = 0;
    while (common < limit && a[common] == b[common]) {
        ++common;
    }
    return std::vector<llama_token>(a.begin(), a.begin() + static_cast<ptrdiff_t>(common));
}

void copy_result_str(const std::string & src, char *& dst, size_t & dst_len, bool alloc_empty) {
    if (src.empty() && !alloc_empty) {
        return;
    }
    dst     = static_cast<char *>(malloc(std::max<size_t>(src.size(), 1)));
    dst_len = src.size();
    std::memcpy(dst, src.data(), src.size());
}

double seconds_since(std::chrono::steady_clock::time_point start) {
    return std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
}

void copy_error(char * error, size_t size, const std::string & text) {
    snprintf(error, size, "%s", text.c_str());
}

} // namespace

extern "C" void cloak_engine_set_lora_scale(cloak_engine * engine, float scale) {
    if (engine && std::isfinite(scale) && scale > 0.0f) {
        engine->lora_scale = scale;
    }
}

extern "C" cloak_engine * cloak_engine_load(const char * model_path, const char * chat_template, const char * lora_path,
                                            const char * mmproj_path,
                                            const char * const * setting_names, const char * const * setting_values,
                                            size_t setting_count, char * error, size_t error_size) {
    configure_metal_environment();
    // common/'s logger is never used; pausing it drops whatever is sent to it.
    common_log_pause(common_log_main());
    llama_log_set(on_log, nullptr);
    mtmd_helper_log_set(on_log, nullptr);
    llama_backend_init();
    struct loading_guard {
        loading_guard() { loading = true; }
        ~loading_guard() { loading = false; }
    } load_scope;
    auto fail = [&](const std::string & msg) -> cloak_engine * {
        copy_error(error, error_size, msg);
        return nullptr;
    };

    ggml_backend_dev_t devices[] = {metal_device(), nullptr};
    if (!devices[0]) {
        return fail("no Metal device");
    }
    const char * spec_mode = std::getenv("CLOAK_LOCAL_SPEC_MODE");
    const bool spec_disabled = spec_mode && std::strcmp(spec_mode, "off") == 0;
    bool want_mtp = false;
    if (!spec_disabled) {
        for (size_t i = 0; i < setting_count; ++i) {
            if (setting_names[i] && std::strcmp(setting_names[i], "load_mtp") == 0
                && setting_values[i] && std::strcmp(setting_values[i], "true") == 0) {
                want_mtp = true;
            }
        }
    }
    const bool engram_lazy_mmap = model_uses_engram_lazy_mmap(model_path);
    auto engine = std::make_unique<cloak_engine>();
    engine->metal_dev = devices[0];
    engine->model.reset(llama_model_load_from_file(model_path, model_params(devices, want_mtp, engram_lazy_mmap)));
    if (!engine->model && want_mtp) {
        // Safe fallback when a model file does not ship an MTP speculative head.
        engine->model.reset(llama_model_load_from_file(model_path, model_params(devices, false, engram_lazy_mmap)));
    }
    if (!engine->model) {
        return fail("llama.cpp could not load the model file");
    }
    if (lora_path && lora_path[0] != '\0') {
        engine->lora = llama_adapter_lora_init(engine->model.get(), lora_path);
        if (!engine->lora) {
            return fail("llama.cpp could not load the LoRA adapter");
        }
    }
    if (mmproj_path && mmproj_path[0] != '\0') {
        // Defer loading the 0.8–1.5 GB vision projector until a turn actually carries images,
        // freeing text-only local turns from paying vision Metal memory overhead.
        FILE * probe = std::fopen(mmproj_path, "rb");
        if (!probe) {
            return fail("llama.cpp could not open the vision projector (mmproj)");
        }
        std::fclose(probe);
        engine->mmproj_path  = mmproj_path;
        engine->media_marker = make_media_marker();
    }
    engine->vocab = llama_model_get_vocab(engine->model.get());
    // The pinned settings go in as llama-server takes chat_template_kwargs,
    // each value as JSON text; enable_thinking, true or false, also sets the
    // template machinery's own thinking switch, as llama-server does.
    for (size_t i = 0; i < setting_count; ++i) {
        const std::string value = setting_values[i];
        engine->template_settings[setting_names[i]] = value;
        if (std::strcmp(setting_names[i], "enable_thinking") == 0) {
            if (value != "true" && value != "false") {
                return fail("enable_thinking is pinned as " + value + ", not true or false");
            }
            engine->enable_thinking = value == "true";
        }
    }
    try {
        engine->templates = common_chat_templates_init(engine->model.get(), chat_template);
        // A template llama.cpp cannot apply fails here, not at every request.
        prompt_tokens(*engine, {message("system", "system"), message("user", "user")});
    } catch (const std::exception & e) {
        return fail(std::string("the chat template does not apply: ") + e.what());
    }
    return engine.release();
}

extern "C" bool cloak_engine_has_vision(const cloak_engine * engine) {
    return engine && (!engine->mmproj_path.empty() || (engine->mtmd && mtmd_support_vision(engine->mtmd.get())));
}

extern "C" void cloak_engine_free(cloak_engine * engine) {
    delete engine;
}

extern "C" void cloak_engine_arm(cloak_engine * engine) {
    engine->cancelled = false;
}

extern "C" void cloak_engine_cancel(cloak_engine * engine) {
    engine->cancelled = true;
}

extern "C" cloak_result cloak_engine_rewrite(cloak_engine * engine, const char * system, const char * user, int32_t max_tokens,
                                             const char * grammar) {
    cloak_result result = {};

    std::vector<llama_token> prompt;
    try {
        prompt = prompt_tokens(*engine, {message("system", system), message("user", user)});
    } catch (const std::exception &) {
        return failed(result, "template", 0);
    }
    result.prompt_tokens = static_cast<int32_t>(prompt.size());

    // Bound the rewrite output budget tightly to the prompt size (Decision R7)
    // instead of allocating a 16,384-token FP16 KV cache (~1.5 GB) for short
    // rewrites. A rewrite never needs more than max(1024, 2*prompt + 512)
    // output tokens while remaining capped by the caller's `max_tokens`.
    const int32_t effective_max = std::max<int32_t>(
        1, std::min<int32_t>(max_tokens, std::max<int32_t>(1024, static_cast<int32_t>(prompt.size()) * 2 + 512)));

    // A fresh isolated context of its own for every rewrite, sized tightly for
    // the prompt plus `effective_max` tokens, with abort_callback wired.
    llama_context_ptr context(llama_init_from_model(
        engine->model.get(),
        context_params(static_cast<uint32_t>(prompt.size()) + static_cast<uint32_t>(effective_max), engine)));
    if (!context) {
        return failed(result, "context", 0);
    }
    result.context_tokens = llama_n_ctx(context.get());
    llama_sampler_ptr greedy(llama_sampler_init_greedy());
    // llama.cpp's grammar sampler: it only masks tokens, and greedy still
    // picks among the rest.
    llama_sampler_ptr constraint(llama_sampler_init_grammar(engine->vocab, grammar, "root"));
    if (!constraint) {
        return failed(result, "grammar", 0);
    }

    // Reuse the exact static system-prompt KV + recurrent state across rewrites
    // (Decision R7) when `prompt` begins with the cached invariant prefix.
    const std::string system_str(system);
    if (engine->cached_system != system_str) {
        engine->cached_system = system_str;
        engine->cached_prefix.clear();
        engine->cached_prefix_state.clear();
        try {
            engine->cached_prefix = system_prefix_tokens(*engine, system);
        } catch (const std::exception &) {
            engine->cached_prefix.clear();
        }
    }

    const size_t prefix_len = engine->cached_prefix.size();
    const bool matches_prefix = prefix_len > 0 && prompt.size() > prefix_len
        && std::equal(engine->cached_prefix.begin(), engine->cached_prefix.end(), prompt.begin());

    auto started = std::chrono::steady_clock::now();
    size_t start_pos = 0;
    if (matches_prefix && !engine->cached_prefix_state.empty()) {
        if (llama_state_seq_set_data(context.get(), engine->cached_prefix_state.data(),
                                     engine->cached_prefix_state.size(), 0) > 0) {
            start_pos = prefix_len;
        }
    }

    reader model(context.get(), static_cast<llama_pos>(start_pos));
    if (matches_prefix && start_pos == 0) {
        // First rewrite for this system prompt: prefill the invariant prefix,
        // snapshot its KV/recurrent state (capped at 64 MiB), then prefill
        // the user suffix.
        if (!read_range(*engine, model, prompt, 0, prefix_len, result)) {
            return result;
        }
        const size_t state_size = llama_state_seq_get_size(context.get(), 0);
        constexpr size_t max_snapshot_bytes = 64ULL * 1024ULL * 1024ULL;
        if (state_size > 0 && state_size <= max_snapshot_bytes) {
            std::vector<uint8_t> snapshot(state_size);
            if (llama_state_seq_get_data(context.get(), snapshot.data(), snapshot.size(), 0) > 0) {
                engine->cached_prefix_state = std::move(snapshot);
            }
        }
        start_pos = prefix_len;
    }
    if (!read_range(*engine, model, prompt, start_pos, prompt.size(), result)) {
        return result;
    }
    result.prompt_seconds = seconds_since(started);

    started = std::chrono::steady_clock::now();
    std::vector<llama_token> output;
    while (true) {
        if (engine->cancelled) {
            return cancelled(result);
        }
        llama_token token = allowed(constraint.get(), greedy.get(), context.get(), engine->vocab,
                                    llama_sampler_sample(greedy.get(), context.get(), -1));
        if (token == LLAMA_TOKEN_NULL) {
            return failed(result, "grammar", 1);
        }
        llama_sampler_accept(constraint.get(), token);
        if (llama_vocab_is_eog(engine->vocab, token)) {
            result.finish = CLOAK_FINISH_STOP;
            break;
        }
        output.push_back(token);
        if (output.size() == static_cast<size_t>(effective_max)) {
            result.finish = CLOAK_FINISH_LENGTH;
            break;
        }
        if (const int32_t code = model.read(&token, 1)) {
            return fail_or_cancel(*engine, result, "generation", code);
        }
    }
    result.generate_seconds      = seconds_since(started);
    result.generated_tokens      = static_cast<int32_t>(output.size());
    result.metal_allocated_bytes = cloak_metal_allocated_bytes();

    // The tokens as text, special tokens written out, so the reply holds
    // exactly what the model generated.
    copy_result_str(common_detokenize(engine->vocab, output, /* special */ true), result.text, result.text_length, true);
    return result;
}

extern "C" cloak_result cloak_engine_answer(cloak_engine * engine, const char * const * roles, const char * const * contents,
                                            const char * const * reasonings, const char * const * tool_calls_jsons,
                                            const char * const * tool_call_ids, const size_t * image_counts,
                                            const cloak_image_buffer * images, size_t total_images, size_t count,
                                            const char * reasoning_effort, const char * tools_json, int32_t max_answer_tokens,
                                            int32_t max_thinking_tokens, uint32_t max_context,
                                            cloak_partial_callback on_partial, void * user_data) {
    cloak_result result = {};

    size_t declared_images = 0;
    if (image_counts) {
        for (size_t i = 0; i < count; ++i) {
            declared_images += image_counts[i];
        }
    }
    if (declared_images != total_images) {
        return failed(result, "vision", 1);
    }
    // Lazily load `mmproj` ONLY when this turn actually carries images, and always free it
    // on scope exit (or right after chunk prefill) so vision weights never linger in Metal RAM.
    struct mtmd_scope_guard {
        cloak_engine * eng;
        ~mtmd_scope_guard() {
            if (eng) {
                eng->mtmd.reset();
            }
        }
    } vision_guard{total_images > 0 ? engine : nullptr};

    std::vector<mtmd_bitmap_ptr> bitmaps;
    if (total_images > 0) {
        if (engine->mmproj_path.empty()) {
            return failed(result, "vision", 2);
        }
        if (!engine->mtmd) {
            mtmd_context_params mparams = mtmd_context_params_default();
            mparams.use_gpu             = true;
            mparams.device              = engine->metal_dev;
            mparams.print_timings       = false;
            mparams.n_threads           = 4;
            mparams.image_marker        = nullptr;
            mparams.media_marker        = engine->media_marker.c_str();
            mparams.flash_attn_type     = LLAMA_FLASH_ATTN_TYPE_ENABLED;
            mparams.warmup              = false;
            engine->mtmd.reset(mtmd_init_from_file(engine->mmproj_path.c_str(), engine->model.get(), mparams));
        }
        if (!engine->mtmd || !mtmd_support_vision(engine->mtmd.get())) {
            return failed(result, "vision", 2);
        }
        if (!images) {
            return failed(result, "vision", 3);
        }
        const mtmd_helper_init_opt init_opt = mtmd_helper_init_opt_default();
        bitmaps.reserve(total_images);
        for (size_t i = 0; i < total_images; ++i) {
            if (!images[i].data || images[i].length == 0) {
                return failed(result, "vision", 3);
            }
            auto wrapped = mtmd_helper_bitmap_init_from_buf(
                engine->mtmd.get(), images[i].data, images[i].length, /* placeholder */ false, init_opt);
            if (wrapped.video_ctx) {
                mtmd_helper_video_free(wrapped.video_ctx);
            }
            if (!wrapped.bitmap || mtmd_bitmap_is_audio(wrapped.bitmap) || mtmd_bitmap_is_voice(wrapped.bitmap)) {
                if (wrapped.bitmap) {
                    mtmd_bitmap_free(wrapped.bitmap);
                }
                return failed(result, "vision", 4);
            }
            bitmaps.emplace_back(wrapped.bitmap);
        }
    }

    std::vector<common_chat_msg> messages;
    messages.reserve(count);
    std::map<std::string, std::string> tool_names_by_id;
    for (size_t i = 0; i < count; ++i) {
        const size_t n_img = image_counts ? image_counts[i] : 0;
        common_chat_msg msg;
        if (n_img > 0) {
            msg.role = roles[i];
            for (size_t j = 0; j < n_img; ++j) {
                common_chat_msg_content_part img_part;
                img_part.type = "media_marker";
                img_part.text = engine->media_marker;
                msg.content_parts.push_back(std::move(img_part));
            }
            if (contents[i] && contents[i][0] != '\0') {
                common_chat_msg_content_part text_part;
                text_part.type = "text";
                text_part.text = contents[i];
                msg.content_parts.push_back(std::move(text_part));
            }
        } else {
            msg = message(roles[i], contents[i]);
        }
        if (reasonings && reasonings[i] && reasonings[i][0] != '\0') {
            msg.reasoning_content = reasonings[i];
        }
        if (tool_calls_jsons && tool_calls_jsons[i] && tool_calls_jsons[i][0] != '\0') {
            try {
                const common_json arr = common_json::parse(tool_calls_jsons[i]);
                if (!arr.is_array()) {
                    return failed(result, "template", 0);
                }
                for (const auto & item : arr) {
                    if (!item.is_object() || !item.contains("function")) {
                        return failed(result, "template", 0);
                    }
                    const auto & fn = item.at("function");
                    common_chat_tool_call call;
                    call.id   = item.value("id", "");
                    call.name = fn.value("name", "");
                    if (fn.contains("arguments")) {
                        const auto & args = fn.at("arguments");
                        call.arguments = args.is_string() ? static_cast<std::string>(args) : args.dump();
                    }
                    if (!call.name.empty()) {
                        if (!call.id.empty()) {
                            tool_names_by_id[call.id] = call.name;
                        }
                        msg.tool_calls.push_back(std::move(call));
                    }
                }
            } catch (const std::exception &) {
                return failed(result, "template", 0);
            }
        }
        if (tool_call_ids && tool_call_ids[i] && tool_call_ids[i][0] != '\0') {
            msg.tool_call_id = tool_call_ids[i];
            const auto it = tool_names_by_id.find(msg.tool_call_id);
            if (it != tool_names_by_id.end()) {
                msg.tool_name = it->second;
            }
        }
        messages.push_back(std::move(msg));
    }

    common_chat_session      chat;
    std::vector<llama_token> prompt;
    mtmd_input_chunks_ptr    chunks;
    size_t                   prompt_n_tokens = 0;
    size_t                   prompt_slots    = 0;
    uint32_t                 eval_batch      = prompt_chunk;

    try {
        chat = common_chat_session(
            engine->templates.get(), engine->vocab,
            template_inputs(
                *engine, std::move(messages), COMMON_REASONING_FORMAT_DEEPSEEK, reasoning_effort, tools_json));
        if (total_images == 0) {
            prompt          = tokenize(*engine, chat.prompt().str());
            prompt_n_tokens = prompt.size();
            prompt_slots    = prompt.size();
        }
    } catch (const std::exception &) {
        return failed(result, "template", 0);
    }

    if (total_images > 0) {
        const std::string prompt_str = chat.prompt().str();
        std::vector<const mtmd_bitmap *> bitmap_ptrs;
        bitmap_ptrs.reserve(bitmaps.size());
        for (const auto & b : bitmaps) {
            bitmap_ptrs.push_back(b.get());
        }
        chunks.reset(mtmd_input_chunks_init());
        mtmd_input_text inp_txt = {
            prompt_str.data(),
            prompt_str.size(),
            /* add_special */ true,
            /* parse_special */ true,
        };
        const int32_t tok_rc = mtmd_tokenize(
            engine->mtmd.get(), chunks.get(), &inp_txt, bitmap_ptrs.data(), bitmap_ptrs.size());
        if (tok_rc != 0) {
            return failed(result, "vision_tokenize", tok_rc);
        }
        const size_t n_chunks = mtmd_input_chunks_size(chunks.get());
        if (n_chunks == 0
            || mtmd_input_chunk_get_type(mtmd_input_chunks_get(chunks.get(), n_chunks - 1)) != MTMD_INPUT_CHUNK_TYPE_TEXT) {
            return failed(result, "vision_tokenize", -1);
        }
        prompt_n_tokens = mtmd_helper_get_n_tokens(chunks.get());
        const size_t prompt_n_pos = static_cast<size_t>(std::max<llama_pos>(0, mtmd_helper_get_n_pos(chunks.get())));
        prompt_slots = std::max(prompt_n_tokens, prompt_n_pos);
        for (size_t i = 0; i < n_chunks; ++i) {
            const mtmd_input_chunk * chunk = mtmd_input_chunks_get(chunks.get(), i);
            if (mtmd_input_chunk_get_type(chunk) != MTMD_INPUT_CHUNK_TYPE_TEXT
                && mtmd_decode_use_non_causal(engine->mtmd.get(), chunk)) {
                const uint32_t needed = static_cast<uint32_t>(mtmd_input_chunk_get_n_tokens(chunk));
                if (needed > eval_batch) {
                    eval_batch = needed;
                }
            }
        }
    }

    result.prompt_tokens = static_cast<int32_t>(prompt_n_tokens);
    // The conversation is never trimmed: one that leaves no room for a whole
    // answer inside the cap is not started.
    if (prompt_slots + static_cast<size_t>(max_answer_tokens) > max_context) {
        result.finish = CLOAK_FINISH_TOO_LONG;
        return result;
    }

    // Reserve room for both thinking and answer budgets up to `max_context`
    // (Decision R7) so thinking models like Inkling 2 Mini don't run out of
    // room before writing their visible answer.
    const size_t available_gen = max_context - prompt_slots;
    const size_t desired_gen   = static_cast<size_t>(max_answer_tokens) + static_cast<size_t>(std::max<int32_t>(0, max_thinking_tokens));
    const uint32_t total_gen_budget = static_cast<uint32_t>(std::min(available_gen, desired_gen));
    const int32_t effective_thinking_cap = static_cast<int32_t>(std::min<size_t>(
        static_cast<size_t>(std::max<int32_t>(0, max_thinking_tokens)),
        available_gen > static_cast<size_t>(max_answer_tokens) ? available_gen - static_cast<size_t>(max_answer_tokens) : 0));

    llama_context_ptr context(llama_init_from_model(
        engine->model.get(), context_params(static_cast<uint32_t>(prompt_slots) + total_gen_budget, engine, eval_batch)));
    if (!context) {
        return failed(result, "context", 0);
    }
    if (engine->lora) {
        float scale = engine->lora_scale;
        if (llama_set_adapters_lora(context.get(), &engine->lora, 1, &scale) != 0) {
            return failed(result, "lora", 0);
        }
    }
    result.context_tokens = llama_n_ctx(context.get());
    common_params_sampling sampling;
    chat.apply_sampling(sampling);
    common_sampler_ptr     sampler;
    try {
        sampler.reset(common_sampler_init(engine->model.get(), sampling));
    } catch (const std::exception &) {
        return failed(result, "sampler", 0);
    }

    auto started = std::chrono::steady_clock::now();
    llama_pos start_gen_pos = 0;
    if (total_images > 0) {
        const size_t n_chunks = mtmd_input_chunks_size(chunks.get());
        for (size_t i = 0; i < n_chunks; ++i) {
            if (engine->cancelled) {
                return cancelled(result);
            }
            const bool logits_last         = (i + 1 == n_chunks);
            const mtmd_input_chunk * chunk = mtmd_input_chunks_get(chunks.get(), i);
            const int32_t eval_rc = mtmd_helper_eval_chunk_single(
                engine->mtmd.get(), context.get(), chunk, start_gen_pos, /* seq_id */ 0,
                static_cast<int32_t>(eval_batch), logits_last, &start_gen_pos);
            if (eval_rc != 0) {
                return fail_or_cancel(*engine, result, "prompt", eval_rc);
            }
        }
        chunks.reset();
        bitmaps.clear();
        // Vision projector is no longer needed once image embeddings are in the KV cache.
        engine->mtmd.reset();
    } else {
        reader prefill(context.get());
        if (!read_prompt(*engine, prefill, prompt, result)) {
            return result;
        }
        start_gen_pos = static_cast<llama_pos>(prompt.size());
    }
    result.prompt_seconds = seconds_since(started);

    reader model(context.get(), start_gen_pos);

    started = std::chrono::steady_clock::now();
    auto last_emit = started;
    common_chat_input pending;
    int32_t           generated       = 0;
    int32_t           thinking_tokens = 0;
    int32_t           answer_tokens   = 0;
    bool              saw_answer      = false;
    std::string       last_emitted;
    bool              thinking_exhausted = false;

    while (true) {
        if (engine->cancelled) {
            return cancelled(result);
        }
        const llama_token token = common_sampler_sample(sampler.get(), context.get(), -1);
        common_sampler_accept(sampler.get(), token, /* is_generated */ true);
        if (llama_vocab_is_eog(engine->vocab, token)) {
            result.finish = CLOAK_FINISH_STOP;
            break;
        }
        pending.append(common_token_to_piece(engine->vocab, token, sampling.preserved_tokens.count(token) > 0), token);
        ++generated;

        // Parse incrementally every 4 tokens (or every ~60 ms) to separate
        // thinking tokens from visible answer tokens and stream answer updates.
        const auto now = std::chrono::steady_clock::now();
        const bool should_parse = (generated % 4 == 0)
            || (std::chrono::duration_cast<std::chrono::milliseconds>(now - last_emit).count() >= 60);
        if (should_parse && !pending.empty()) {
            try {
                const auto & parsed = chat.feed(pending);
                pending = {};
                if (!parsed.content.empty() || !parsed.tool_calls.empty()) {
                    saw_answer = true;
                    if (on_partial && !parsed.content.empty() && parsed.content != last_emitted) {
                        last_emitted = parsed.content;
                        on_partial(last_emitted.data(), last_emitted.size(), user_data);
                    }
                    last_emit = now;
                }
            } catch (const std::exception &) {
                return failed(result, "parse", 0);
            }
        }

        if (saw_answer) {
            ++answer_tokens;
            if (answer_tokens >= max_answer_tokens || generated >= static_cast<int32_t>(total_gen_budget)) {
                result.finish = CLOAK_FINISH_LENGTH;
                break;
            }
        } else {
            ++thinking_tokens;
            if ((effective_thinking_cap > 0 && thinking_tokens >= effective_thinking_cap)
                || generated >= static_cast<int32_t>(total_gen_budget)) {
                thinking_exhausted = true;
                break;
            }
        }

        if (const int32_t code = model.read(&token, 1)) {
            return fail_or_cancel(*engine, result, "generation", code);
        }
    }
    result.generate_seconds      = seconds_since(started);
    result.generated_tokens      = generated;
    result.metal_allocated_bytes = cloak_metal_allocated_bytes();

    std::string answer;
    std::string reasoning;
    std::string tool_calls_json;
    try {
        const auto finished = chat.finish(pending);
        answer          = finished.content;
        reasoning       = finished.reasoning_content;
        tool_calls_json = serialize_tool_calls_json(finished.tool_calls);
    } catch (const std::exception &) {
        return failed(result, "parse", 0);
    }
    if (answer.empty() && tool_calls_json.empty()) {
        if (thinking_exhausted || result.finish == CLOAK_FINISH_LENGTH) {
            result.finish = CLOAK_FINISH_THINKING_EXHAUSTED;
            return result;
        }
        return failed(result, "answer", 0);
    }
    if (on_partial && !answer.empty() && answer != last_emitted) {
        on_partial(answer.data(), answer.size(), user_data);
    }
    copy_result_str(answer, result.text, result.text_length, true);
    copy_result_str(reasoning, result.reasoning, result.reasoning_length, false);
    copy_result_str(tool_calls_json, result.tool_calls_json, result.tool_calls_json_length, false);
    return result;
}

extern "C" void cloak_result_free(cloak_result * result) {
    free(result->text);
    result->text = nullptr;
    free(result->reasoning);
    result->reasoning = nullptr;
    free(result->tool_calls_json);
    result->tool_calls_json = nullptr;
}

extern "C" uint64_t cloak_engine_weights_bytes(const cloak_engine * engine) {
    return llama_model_size(engine->model.get());
}

extern "C" uint64_t cloak_metal_allocated_bytes(void) {
    // Metal's recommended working set less what is free; llama.cpp clips it
    // at the working set, which these models stay well under.
    size_t free = 0, total = 0;
    ggml_backend_dev_memory(metal_device(), &free, &total);
    return total - free;
}
