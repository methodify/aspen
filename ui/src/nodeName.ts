// A node by its name in the console's copy, never "this node": a console
// attached through a relay reads "this node" as the machine it sits on.

import { useEffect, useState } from "react";
import { api } from "./api";

/** The node this console talks to, by name, asked once. */
let selfName: Promise<string> | null = null;

/** `node`'s name; for an empty `node`, the name of the node this console
 *  talks to. "its node" only until the answer arrives. */
export function useNodeName(node: string | null | undefined): string {
  const [name, setName] = useState(node ?? "");
  useEffect(() => {
    if (node) {
      setName(node);
      return;
    }
    let live = true;
    (selfName ??= api
      .node()
      .then((n) => n.node)
      .catch(() => {
        selfName = null;
        return "";
      })).then((n) => {
      if (live && n) setName(n);
    });
    return () => {
      live = false;
    };
  }, [node]);
  return name || "its node";
}
