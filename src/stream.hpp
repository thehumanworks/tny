#pragma once
#include "tny.hpp"
#include <curl/curl.h>
#include <set>

namespace tny {
// No command leaves this decoder until the entire HTTP response and the
// provider's completion marker agree. Deltas alone never authorize execution.
struct Stream {
    IO &io;
    Usage &usage;
    const Tokens prior = usage;
    std::optional<size_t> prompt_tokens, output_tokens, cache_tokens;
    bool chat, complete = false, sse = false;
    Message msg{"assistant", ""};
    std::map<size_t, Call> calls;
    std::map<size_t, string> texts, reasoning;
    string pending, event;
    size_t bytes = 0, scanned = 0;
    std::exception_ptr error;
    Stream(IO &i, Usage &u, bool chat) : io(i), usage(u), chat(chat) {}
    void tokens(Value u) {
        if (!u.object()) return;
        // A stream can split or repeat its cumulative counts. Retain the
        // latest value for each field, counted once against the pre-request totals.
        auto update = [](std::optional<size_t> &count, Value v) {
            if (yyjson_is_uint(v.v)) count = v.integer();
        };
        update(prompt_tokens, u[chat ? "prompt_tokens" : "input_tokens"]);
        update(output_tokens, u[chat ? "completion_tokens" : "output_tokens"]);
        update(cache_tokens,
               u[chat ? "prompt_tokens_details" : "input_tokens_details"]["cached_tokens"]);
        auto input = prompt_tokens.value_or(0), output = output_tokens.value_or(0);
        size_t room = SIZE_MAX - prior.input - prior.output;
        if (input > room || output > room - input) return;
        bool known = prompt_tokens && cache_tokens && *cache_tokens <= input;
        usage.input = prior.input + input;
        usage.output = prior.output + output;
        usage.cached = prior.cached + (known ? *cache_tokens : 0);
        usage.reported = prior.reported + (prompt_tokens && output_tokens);
        usage.cache_reports = prior.cache_reports + known;
    }
    void emit(string text) {
        if (text.empty()) return;
        usage.mark_output();
        io.text(text);
        msg.content += text;
    }
    void item(Value v, size_t i) {
        auto type = v["type"].str();
        if (type == "function_call") {
            auto &c = calls[i];
            c.id = v["call_id"].str(c.id);
            c.name = v["name"].str(c.name);
            auto args = v["arguments"].str();
            if (!args.empty()) c.args = std::move(args);
            if (!c.name.empty() || !c.args.empty()) usage.mark_output();
        } else if (type == "message") {
            auto content = v["content"];
            string t;
            for (size_t j = 0; j < content.count(); ++j) {
                auto part = content.at(j);
                t += part["text"].str(part["refusal"].str());
            }
            if (!t.empty()) {
                usage.mark_output();
                texts[i] = std::move(t);
            }
        } else if (type == "reasoning" && v["encrypted_content"].is_string()) {
            reasoning[i] = v.dump();
        }
    }
    void responses(Value v) {
        string type = v["type"].str();
        size_t i = v["output_index"].integer();
        if (type == "response.completed" || (!sse && v["output"].array())) {
            auto r = v["response"] ? v["response"] : v;
            tokens(r["usage"]);
            if (r["status"].str("completed") != "completed")
                throw Error("response did not complete");
            auto output = r["output"];
            if (output.count()) {
                // The final response is authoritative, even if deltas were missing.
                auto previous = std::move(calls);
                calls.clear();
                texts.clear();
                reasoning.clear();
                for (size_t j = 0; j < output.count(); ++j) {
                    auto x = output.at(j);
                    item(x, j);
                    if (x["type"].str() == "function_call" && calls[j].args.empty() &&
                        previous.contains(j) && previous[j].id == calls[j].id)
                        calls[j].args = previous[j].args;
                }
            }
            complete = true;
        } else if (type == "response.output_item.done" || type == "response.output_item.added")
            item(v["item"], i);
        else if (type == "response.function_call_arguments.delta" ||
                 type == "response.function_call_arguments.done") {
            auto &args = calls[i].args;
            if (type.ends_with(".delta")) args += v["delta"].str();
            else args = v["arguments"].str();
            if (!args.empty()) usage.mark_output();
        } else if (type == "response.output_text.delta" || type == "response.refusal.delta")
            emit(v["delta"].str());
        else if (type == "response.failed" || type == "response.incomplete" || type == "error") {
            tokens(v["response"]["usage"]);
            throw Error(type + ": " + v["response"]["error"]["message"].str(v["message"].str()));
        }
    }
    void completion(Value v) {
        tokens(v["usage"]);
        auto choice = v["choices"].at(0);
        if (!choice) return;
        if (complete) throw Error("extra chat choice");
        auto d = choice["delta"] ? choice["delta"] : choice["message"];
        emit(d["content"].str(d["refusal"].str()));
        msg.reasoning_text += d["reasoning_content"].str();
        // Keep signed Chat Completions blocks in arrival order across tool calls.
        auto details = d["reasoning_details"];
        for (size_t i = 0; i < details.count(); ++i)
            append(msg.reasoning_details, details.at(i).dump());
        auto list = d["tool_calls"];
        for (size_t i = 0; i < list.count(); ++i) {
            auto x = list.at(i);
            Call &c = calls[x["index"].integer(i)];
            c.id += x["id"].str();
            c.name += x["function"]["name"].str();
            c.args += x["function"]["arguments"].str();
            if (!c.name.empty() || !c.args.empty()) usage.mark_output();
        }
        auto finish = choice["finish_reason"].str();
        if (finish.empty()) return;
        if (finish != (calls.empty() ? "stop" : "tool_calls"))
            throw Error("invalid chat finish: " + finish);
        complete = true;
    }
    void dispatch(string_view data) {
        if (data.empty() || data == "[DONE]") return;
        Doc v(data);
        if (v["error"].object()) throw Error(v["error"]["message"].str("provider error"));
        if (chat) completion(v);
        else if (!complete) responses(v);
        else throw Error("event after response.completed");
    }
    void flush() {
        dispatch(event);
        event.clear();
    }
    void feed(string_view data) {
        bytes += data.size();
        if (bytes > 64 * 1024 * 1024) throw Error("provider response too large");
        pending += data;
        // A JSON response can also span several lines.
        if (!sse && pending.find_first_not_of(" \r\n\t") != string::npos &&
            pending[pending.find_first_not_of(" \r\n\t")] == '{')
            return;
        size_t pos = 0, end;
        while ((end = pending.find('\n', scanned)) != string::npos) {
            scanned = end + 1;
            string_view line(pending.data() + pos, end - pos);
            if (line.ends_with('\r')) line.remove_suffix(1);
            if (line.empty()) flush();
            if (line.starts_with("data:")) {
                sse = true;
                line.remove_prefix(5);
                if (line.starts_with(' ')) line.remove_prefix(1);
                if (!event.empty()) event += '\n';
                event += line;
            }
            pos = end + 1;
        }
        if (pos) pending.erase(0, pos);
        scanned = pending.size();
    }
    Message finish() {
        if (sse) {
            feed("\n");
            flush();
        } else dispatch(pending);
        if (!complete) throw Error("incomplete response");
        string final;
        for (auto &[i, t] : texts) final += t;
        if (!final.empty() && final != msg.content) {
            if (!final.starts_with(msg.content)) throw Error("inconsistent streamed text");
            emit(final.substr(msg.content.size()));
        }
        for (auto &[i, r] : reasoning) append(msg.reasoning, r);
        std::set<string> ids;
        for (auto &[i, c] : calls) {
            if (c.id.empty() || c.name.empty() || !ids.insert(c.id).second)
                throw Error("invalid tool call");
            msg.calls.push_back(std::move(c));
        }
        if (msg.content.empty() && msg.calls.empty()) throw Error("empty response");
        return std::move(msg);
    }
    static size_t receive(char *data, size_t size, size_t count, void *opaque) noexcept {
        auto &s = *static_cast<Stream *>(opaque);
        try {
            s.feed({data, size * count});
            return size * count;
        } catch (...) {
            s.error = std::current_exception();
            return 0;
        }
    }
    static int progress(void *p, curl_off_t, curl_off_t, curl_off_t, curl_off_t) noexcept {
        return static_cast<IO *>(p)->cancelled();
    }
};

} // namespace tny
