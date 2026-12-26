// Whose a machine is, and what the console offers because of it (w-d221).
import type { MeshInfo, MeshPeer, OrgController } from "./api";

/** The organization whose controller signs this node's first mesh. Nobody
 *  holds that mesh's root key on a machine, so a new one joins through the
 *  controller. */
export function primaryOrg(mesh: MeshInfo | null | undefined): OrgController | null {
  return (mesh?.meshes ?? []).find((m) => m.primary)?.controller ?? null;
}

/** Whether to offer what only a machine's own person may do. A node that
 *  doesn't say whose a machine is leaves it as it was. */
export const yours = (p: Pick<MeshPeer, "whose">): boolean => p.whose !== "other" && p.whose !== "service";
