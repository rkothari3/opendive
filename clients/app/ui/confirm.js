import { $, invoke, on } from "./dom.js";
import { initial, reduce } from "./state.js";

let state = initial;
let ends = 0;

const reply = (approved) => () => {
  if (!state.confirm) return;
  const command = { type: "replyConfirm", id: state.confirm.id, approved };
  for (const b of [$("cancel"), $("now")]) b.disabled = true;
  invoke("send", { command });
};
$("cancel").onclick = reply(false);
$("now").onclick = reply(true);

function tick() {
  if (!state.confirm) return;
  const left = Math.max(0, (ends - performance.now()) / 1000);
  $("seconds").textContent = `Cancels in ${Math.ceil(left)} s`;
  $("left").style.strokeDasharray = `${(100 * left) / state.confirm.seconds} 100`;
  requestAnimationFrame(tick);
}

on("opendive", (event) => {
  const before = state.confirm;
  state = reduce(state, event);
  if (!state.confirm || state.confirm === before) return;
  ends = performance.now() + state.confirm.seconds * 1000;
  $("what").textContent = state.confirm.summary;
  for (const b of [$("cancel"), $("now")]) b.disabled = false;
  if (!before) tick();
});
