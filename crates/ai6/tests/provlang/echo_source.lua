-- A Source provider written in Lua, served by guatiao's Lua source. The kind is the host's:
-- its description comes from the Station's `kinds.json`, so nothing here says what a slot takes.

local M = { _VERSION = "1.0.0" }

local Echo = { name = "Echo, in Lua", kinds = { "ai6_source" } }

function Echo:poll(request)
  return {
    items = {
      {
        id = "lua/echo#1",
        title = "from lua",
        body = "",
        labels = { "lua" },
        updated = "2026-12-01T00:00:00Z",
      },
    },
    cursor = "c1",
  }
end

M.providers = { echo = Echo }

return M
