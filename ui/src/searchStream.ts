// A mesh search that fills in as nodes answer (w-771b). The node answers
// `stream=true` at once with a job; this polls the job and hands each
// answer so far to `onUpdate` until every node has answered or timed out.
// A node before streaming ignores the flag and answers whole, once.
import { api, type SearchResult } from "./api";

type Opts = NonNullable<Parameters<typeof api.search>[1]>;

export interface SearchStream {
  /** Resolves with the last answer, when done or stopped. */
  done: Promise<SearchResult>;
  /** Stop waiting on nodes that haven't answered; keeps what came. */
  stop: () => void;
}

const sleep = (ms: number) => new Promise((r) => window.setTimeout(r, ms));

export function streamSearch(q: string, opts: Omit<Opts, "stream">, onUpdate: (r: SearchResult) => void): SearchStream {
  let stopped = false;
  let job: string | undefined;
  let last: SearchResult | null = null;
  const done = (async () => {
    let r = await api.search(q, { ...opts, stream: true });
    job = r.job;
    if (stopped) {
      // Stopped before the node answered: let the node stop too.
      if (job) api.searchCancel(job).catch(() => {});
      return r;
    }
    last = r;
    onUpdate(r);
    if (!job) return r;
    let wait = 200;
    while (!stopped && !r.done) {
      await sleep(wait);
      wait = Math.min(wait + 100, 600);
      if (stopped) break;
      try {
        r = await api.searchJob(job);
      } catch {
        // The job is gone (expired, or the node restarted): keep what came.
        break;
      }
      if (stopped) break;
      last = r;
      onUpdate(r);
    }
    return last;
  })();
  return {
    done,
    stop: () => {
      if (stopped) return;
      stopped = true;
      if (job) {
        api
          .searchCancel(job)
          .then((r) => onUpdate(r))
          .catch(() => {
            if (last) onUpdate({ ...last, done: true, pending: [] });
          });
      }
    },
  };
}
