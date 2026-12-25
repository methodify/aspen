// The mesh's machines as Settings needs them, and one node's settings.
import { useCallback, useEffect, useState } from "react";
import { api, type MeshInfo, type Settings } from "../api";
import { usePoll, type Poll } from "../hooks";

export interface Machine {
  node: string;
  self: boolean;
  up: boolean;
}

export function machinesOf(mesh: MeshInfo | null): Machine[] {
  if (!mesh) return [];
  return [
    { node: mesh.node, self: true, up: true },
    ...(mesh.peers ?? []).filter((p) => !p.node.startsWith("console-")).map((p) => ({ node: p.node, self: false, up: p.link_up })),
  ];
}

export function useMachines(): { list: Machine[]; poll: Poll<MeshInfo> } {
  const poll = usePoll(api.mesh, 15000);
  return { list: machinesOf(poll.data), poll };
}

/** The `?node=` for a machine: none for the one the console talks to. */
export const nodeArg = (m: Machine): string | undefined => (m.self ? undefined : m.node);

/** Why a machine's settings can't be read, in the console's words. */
export function whyNot(m: Machine, error: string): string {
  if (/unknown (remote )?op/i.test(error)) return `${m.node} runs a version of Aspen that can't do this yet. Update Aspen there, or open its own console.`;
  if (/forbidden/i.test(error)) return `Only ${m.node}'s owner sees and changes its settings.`;
  return `${m.node} didn't answer: ${error}`;
}

/** Save a patch, and say it in the console's words when it's refused. */
export async function saveTo(m: Machine, patch: Settings): Promise<void> {
  try {
    await api.saveSettings(patch, nodeArg(m));
  } catch (e) {
    const why = e instanceof Error ? e.message : String(e);
    throw new Error(/unknown (remote )?op|forbidden/i.test(why) ? whyNot(m, why) : why.replace(/^via node '[^']*': /, ""));
  }
}

export interface MachineSettings {
  m: Machine;
  settings: Settings | null;
  why: string | null;
}

/** Every machine's settings; `reload` after a change. */
export function useAllSettings(list: Machine[]): { all: MachineSettings[] | null; reload: () => Promise<void> } {
  const [all, setAll] = useState<MachineSettings[] | null>(null);
  const key = list.map((m) => `${m.node}:${m.up}`).join(" ");
  const reload = useCallback(async () => {
    if (list.length === 0) return;
    const got = await Promise.all(
      list.map(async (m): Promise<MachineSettings> => {
        if (!m.up) return { m, settings: null, why: `${m.node} is off or can't be reached.` };
        try {
          return { m, settings: await api.settings(nodeArg(m)), why: null };
        } catch (e) {
          return { m, settings: null, why: whyNot(m, e instanceof Error ? e.message : String(e)) };
        }
      }),
    );
    setAll(got);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  useEffect(() => {
    void reload();
  }, [reload]);
  return { all, reload };
}

/** Change a setting on every machine that can be reached. Answers with the
 *  ones it missed, or throws when none took it. `mine`: a machine that
 *  refuses because it's someone else's isn't missed. */
export async function saveEverywhere(list: Machine[], patch: Settings, mine = false): Promise<string | void> {
  const got = await Promise.all(
    list.map(async (m) => {
      if (!m.up) return `${m.node} is off`;
      try {
        await saveTo(m, patch);
        return null;
      } catch (e) {
        return e instanceof Error ? e.message : String(e);
      }
    }),
  );
  const missed = got.filter((x): x is string => x !== null && !(mine && /^only .*'s owner/i.test(x)));
  if (missed.length > 0 && got.every((x) => x !== null)) throw new Error(missed.join(" "));
  if (missed.length > 0) return `Saved, but not everywhere. ${missed.map((x) => (x.endsWith(".") ? x : `${x}.`)).join(" ")} Set it again when you can.`;
}
