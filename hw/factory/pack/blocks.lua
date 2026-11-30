-- Pandoc filter for the factory pack (build.py). Each fenced div with a kind class (.text, .step, .criterion,
-- .limit, .target, .acceptable, .defect) becomes a pair of markers around its HTML, which build.py reads and lays out.
-- <!--b kind id scene--> ... <!--/b-->
local KINDS = { text = true, step = true, criterion = true, limit = true, target = true, acceptable = true, defect = true }

function Div(el)
  for _, c in ipairs(el.classes) do
    if KINDS[c] then
      local scene = el.attributes["scene"] or "-"
      local open = string.format("<!--b %s %s %s-->", c, el.identifier ~= "" and el.identifier or "-", scene)
      local out = { pandoc.RawBlock("html", open) }
      for _, b in ipairs(el.content) do table.insert(out, b) end
      table.insert(out, pandoc.RawBlock("html", "<!--/b-->"))
      return out
    end
  end
end

-- Every error code (P1-03, I1-10, X0-12) and every I2C in a monospace face whose capital I has bars, so I1 never reads as 11
-- (the maintainer's review, 2026-11-29). Punctuation round the code stays outside it.
function Str(el)
  local pre, c, post = el.text:match("^([^%w]*)([PCUBKWDSIRMFX][0-4]%-%d%d)([^%w]*)$")
  if not c then pre, c, post = el.text:match("^(.-)(I2C%d?)([^%w]*)$") end  -- I2C and I2C0 too, never 12C
  if c then
    local out = {}
    if pre ~= "" then table.insert(out, pandoc.Str(pre)) end
    table.insert(out, pandoc.Span(pandoc.Str(c), {class = "ec"}))
    if post ~= "" then table.insert(out, pandoc.Str(post)) end
    return out
  end
end
