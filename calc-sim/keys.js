// Keys the simulator owns (Tab = wheel press, F1-F6 = function row, Esc = C (Shift+Esc = AC), arrows = wheel,
// Backspace = DEL): keep the browser from acting on them (help, focus move, back, scroll).
// A separate file, not an inline script: the embed page is served under the CSP
// `script-src 'self' 'wasm-unsafe-eval'` (docs/design/sim-embed-api.md §2, EMB1-T2).
// In embed mode Tab is NOT owned: Tab and Shift+Tab must move focus out of the frame (WCAG 2.1.2,
// no keyboard trap; design §2). Embed mode is the canvas's data-embed attribute (embed.html) or
// ?embed=1 (index.html), checked at key time because this script runs before the canvas exists.
var OWNED = ['Tab', 'F1', 'F2', 'F3', 'F4', 'F5', 'F6', 'Escape', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Backspace'];
// The same two tests as the wasm entry (main.rs, embed_web.rs params): they must agree, or Tab is
// trapped in a page that one side calls an embed and the other does not.
function calcSimEmbed() {
  var c = document.getElementById('calc_canvas');
  return (c && c.getAttribute('data-embed') === '1') ||
    new URLSearchParams(location.search).get('embed') === '1';
}
// eframe calls preventDefault() on Tab whenever the canvas has focus (eframe 0.37
// src/web/events.rs, should_prevent_default_for_key), with no option to turn it off. This listener
// is on window in the capture phase, so it runs before eframe's listener on the canvas: for Tab in
// embed mode it stops the event there, so eframe never sees it and the browser's own focus move
// happens.
function tabLeaves(e) {
  if (e.key === 'Tab' && calcSimEmbed()) {
    e.stopImmediatePropagation();
    return true;
  }
  return false;
}
window.addEventListener('keydown', function (e) {
  if (tabLeaves(e)) return;
  if (OWNED.indexOf(e.key) >= 0) e.preventDefault();
}, true);
window.addEventListener('keyup', tabLeaves, true);
