"""Tiny KiCad s-expression reader (stdlib only) for the pre-order checks."""
import re
_tok = re.compile(r'\(|\)|"(?:\\.|[^"\\])*"|[^\s()"]+')
def parse(text):
    stack, cur = [], []
    for m in _tok.finditer(text):
        t = m.group(0)
        if t == '(':
            stack.append(cur); cur = []
        elif t == ')':
            done = cur; cur = stack.pop(); cur.append(done)
        else:
            cur.append(t[1:-1] if t[0] == '"' else t)
    return cur[0]
def find(node, name):
    return [c for c in node if isinstance(c, list) and c and c[0] == name]
def first(node, name):
    r = find(node, name)
    return r[0] if r else None
