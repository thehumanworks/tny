local terminal = "com.superlogical.terminal"

local function tiny(shortcut, title, key)
  local function send(ctx)
    if not ctx.block_id then return false end
    local status = rex.block.call(terminal, "program_status", {})
    for _, record in ipairs(status and status.records or {}) do
      if record.app == "tny" and (not record.id or record.id == "") then
        local result = rex.block.call(terminal, "write", {data = string.char(key:byte() - 96)})
        return result and result.bytes_written == 1 or false
      end
    end
    return false
  end
  rex.action {name = "tny_" .. shortcut, title = "Tiny · " .. title, run = send}
  rex.bind("cmd+alt+" .. shortcut, send)
end

tiny("a", "Agents", "t")
tiny("j", "Next agent", "n")
tiny("k", "Previous agent", "p")
tiny("g", "Use a card", "g")
tiny("v", "Paste image", "v")
tiny("r", "Realtime voice", "r")
tiny("o", "Model", "o")
tiny("e", "Effort", "e")
tiny("f", "Fullscreen", "f")

local flags = { ["--fullscreen"] = "keep" }
for _, name in ipairs({"model", "wire-api", "provider", "base-url", "effort", "max-steps",
                       "permission-mode", "remote", "remote-cwd", "cwd", "context-window", "voice-model"}) do
  flags["--" .. name] = {"keep", values = 1}
end
rex.set("resume.trust.tny", {
  command = {"tny", "--resume", rex.match.id},
  except = {"login", "logout", "ask", "voice", "rex"},
  flags = flags,
})
