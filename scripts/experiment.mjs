// Debug bridge helpers. Set PROGRAVITY_DEV_BRIDGE_TOKEN in the app and this shell.
//
//   node scripts/experiment.mjs status   check whether the hollow host is open (PROGRAVITY_EXPERIMENT=1)
//   node scripts/experiment.mjs log      print connection, MCP, engine and binding log lines
const [cmd] = process.argv.slice(2);
const TOKEN = process.env.PROGRAVITY_DEV_BRIDGE_TOKEN;
if (!TOKEN) throw new Error('Set PROGRAVITY_DEV_BRIDGE_TOKEN');
const bridge = async (path, body) => {
  const r = await fetch(`http://127.0.0.1:47321${path}`, {
    method: body ? 'POST' : 'GET', headers: { 'x-token': TOKEN, 'content-type': 'application/json' }, body: body && JSON.stringify(body),
  });
  if (!r.ok) throw new Error(`${path}: HTTP ${r.status}`);
  return r.json();
};

if (cmd === 'status') {
  const result = await bridge('/experiment', { action: cmd });
  if (result.error) throw new Error(result.error);
  console.log(JSON.stringify(result));
} else if (cmd === 'log') {
  for (const l of await bridge('/log')) if (/relay|mcp|connect|token|engine|binding|probe|called by|no single running/.test(l)) console.log(l);
} else {
  throw new Error('Unknown command');
}
