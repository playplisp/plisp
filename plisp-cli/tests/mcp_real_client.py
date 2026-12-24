"""Drive `plisp mcp` with the official MCP Python client (PLI-105).

Not part of CI (it needs `pip install mcp`). Run it after a change to plisp-cli/src/mcp.rs:
  python3 -m venv /tmp/v && /tmp/v/bin/pip install mcp
  PLISP=target/debug/plisp /tmp/v/bin/python plisp-cli/tests/mcp_real_client.py
"""
import asyncio, os, sys
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

PLISP = os.environ.get("PLISP", "target/debug/plisp")


async def main():
    params = StdioServerParameters(
        command=PLISP, args=["mcp"], env={"PLISP_MCP_TIMEOUT_MS": "1500", "PATH": os.environ["PATH"]}
    )
    async with stdio_client(params) as (r, w):
        async with ClientSession(r, w) as s:
            init = await s.initialize()
            print("server:", init.server_info.name, init.server_info.version, "protocol", init.protocol_version)
            tools = await s.list_tools()
            print("tools:", [t.name for t in tools.tools])

            async def call(tool, **a):
                res = await s.call_tool(tool, a)
                text = res.content[0].text
                print(f"{tool}{a if len(str(a)) < 70 else '...'} -> isError={res.is_error}\n    " + text[:200].replace("\n", "\n    "))
                return res

            ok = await call("plisp_eval", code="(def my-sq (fn [x] (* x x))) (map my-sq (range 5))")
            assert not ok.is_error and "(0 1 4 9 16)" in ok.content[0].text
            loop = await call("plisp_eval", code="(loop [] (recur))")
            assert loop.is_error
            mem = await call("plisp_eval", code="(count (vec (range 100000000)))")
            assert mem.is_error and "out of memory" in mem.content[0].text
            await call("plisp_reset")
            again = await call("plisp_eval", code="(my-sq 3)")
            assert again.is_error  # reset dropped my-sq
            doc = await call("plisp_docs", name="reduce")
            assert not doc.is_error
            sh = await call("plisp_eval", code='(slurp "/etc/passwd")')
            assert sh.is_error and "root:" not in sh.content[0].text
            try:
                await s.call_tool("nothing", {})
                raise SystemExit("an unknown tool was accepted")
            except Exception as e:
                print("unknown tool refused:", type(e).__name__)
            print("PASS")


asyncio.run(main())
