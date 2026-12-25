// The settings this browser keeps: how the console looks, how a
// conversation reads, what raises a notice, and which meshes it opens.
import { useEffect, useState } from "react";
import { setThemeValue, useTheme } from "../components";
import { useMedia } from "../hooks";
import { NOTICE_KINDS, useNotices, usePush } from "../notices";
import { AttachBody, useDirect } from "../pages/Attach";
import { recapOnReturn, storeRecapOnReturn } from "../pages/catchUp";
import { loadRenderMode, loadShowTimes, storeRenderMode, storeShowTimes, type RenderMode } from "../pages/sessionExtras";
import { Act, Block, Card, Chips, Choose, Pick, Row, Switch } from "./kit";
import { useMachines } from "./machines";

const KINDS = NOTICE_KINDS.map((k) => ({ id: k.kind as string, label: k.label, hint: k.hint }));

export function Appearance() {
  const [theme] = useTheme();
  const narrow = useMedia("(max-width: 1100px)");
  const [wide, setWide] = useState(() => localStorage.getItem("aspen.rail") !== "narrow");
  // The column also opens and closes from its own head and by [.
  useEffect(() => {
    const on = () => setWide(localStorage.getItem("aspen.rail") !== "narrow");
    window.addEventListener("aspen:rail-is", on);
    return () => window.removeEventListener("aspen:rail-is", on);
  }, []);
  return (
    <Card>
      <Row id="theme">
        <Choose<string> value={theme} options={[["system", "System"], ["light", "Light"], ["dark", "Dark"]]} save={setThemeValue} />
      </Row>
      <Row
        id="column"
        help={<>Beside every page. To show or hide it at any time, press <kbd>[</kbd>.</>}
        off={narrow ? "This window is too narrow to keep it open. In a wider one, you can." : undefined}
      >
        <Switch on={wide} disabled={narrow} save={() => window.dispatchEvent(new Event("aspen:rail"))} />
      </Row>
    </Card>
  );
}

export function Conversations() {
  return (
    <Card>
      <Row id="show" help="Replies only leaves out tool calls. Console looks like the runtime's own. Source is the text as the agent wrote it.">
        <Pick<RenderMode> value={loadRenderMode()} options={[["chat", "Chat"], ["replies", "Replies only"], ["console", "Console"], ["source", "Source"]]} save={storeRenderMode} />
      </Row>
      <Row id="times" help="When each message was written.">
        <Switch on={loadShowTimes()} save={storeShowTimes} />
      </Row>
      <Row id="recap" help="After five minutes away, a short summary of what the agent did. Claude agents only.">
        <Switch on={recapOnReturn()} save={storeRecapOnReturn} />
      </Row>
    </Card>
  );
}

export function Notices() {
  const { prefs, setPrefs, requestBrowser } = useNotices();
  const push = usePush();
  const { list } = useMachines();
  const blocked = "Notification" in window && Notification.permission === "denied";
  return (
    <>
      <Card title="While the console is open">
        <Row id="toasts">
          <Switch on={prefs.toasts} save={(v) => setPrefs({ ...prefs, toasts: v })} />
        </Row>
        <Row id="browser" off={blocked ? "This browser blocks notifications from Aspen. To allow them, change the page's permissions in the browser." : undefined}>
          <Switch
            on={prefs.browser}
            disabled={blocked && !prefs.browser}
            save={async (v) => {
              if (v && (await requestBrowser()) !== "granted") throw new Error("the browser didn't allow it");
              setPrefs({ ...prefs, browser: v });
            }}
          />
        </Row>
        <Row id="kinds" wide>
          <Chips
            on={KINDS.filter((k) => prefs.kinds[k.id] !== false).map((k) => k.id)}
            options={KINDS}
            save={(on) => setPrefs({ ...prefs, kinds: Object.fromEntries(KINDS.map((k) => [k.id, on.includes(k.id)])) })}
          />
        </Row>
        {list.length > 1 && (
          <Row id="muted" wide>
            <Chips
              on={list.filter((m) => !prefs.mutedNodes[m.node]).map((m) => m.node)}
              options={list.map((m) => ({ id: m.node, label: m.node }))}
              save={(on) => setPrefs({ ...prefs, mutedNodes: { ...prefs.mutedNodes, ...Object.fromEntries(list.map((m) => [m.node, !on.includes(m.node)])) } })}
            />
          </Row>
        )}
      </Card>
      <Card title="While it's closed">
        <Row
          id="push"
          help="Your phone or computer shows them as its own notifications."
          off={
            !push.supported
              ? push.ios
                ? "On an iPhone or iPad, first add Aspen to the Home Screen (Share, then Add to Home Screen), and open it from there."
                : "This browser can't receive them."
              : !push.on && push.elsewhere.length > 0
                ? `On in ${push.elsewhere.join(", ")}. To get them from this mesh, turn it on here too.`
                : undefined
          }
        >
          <Switch on={push.on} disabled={!push.supported} save={push.turn} />
          {push.on && <Act label="Send a test" run={push.test} />}
        </Row>
        <Row id="push-kinds" wide off={push.supported && !push.on ? "These apply once you turn on Send to this device." : undefined}>
          <Chips on={push.kinds} options={KINDS} disabled={!push.supported} save={push.choose} />
        </Row>
      </Card>
    </>
  );
}

export function Connections() {
  const direct = useDirect();
  return (
    <>
      <Card>
        <Row id="direct" help={`Faster than the relay on the same network. It needs a browser that trusts the mesh's certificate. ${direct.now}`}>
          <Switch on={direct.on} save={direct.turn} />
        </Row>
      </Card>
      <Block id="connect">
        <AttachBody />
      </Block>
    </>
  );
}
