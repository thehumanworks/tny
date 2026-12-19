-- One decision per event. Each evaluation starts in a fresh VM.
-- e.kind = start, reply or results. e.step, e.model, e.text, e.remote.
-- e.commands contains the proposed terminal calls, e.outputs the last results.
-- Return {infer=true, context="..."}, {run={"cmd"}, parallel=true}, or {answer="..."}.
-- Preserve one command per proposed call. Use run at start or after results for new jobs.
return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  if e.kind == "reply" then return {answer=e.text} end
  return {infer=true}
end
