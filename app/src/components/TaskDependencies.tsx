// The two ends of a task's dependencies on its detail pane: the tasks it waits on, then the tasks that
// wait on it. Ended ones stay listed, so the pane still says what the work followed from once nothing
// is in the way. Red is kept for what is in the way now — a blocker that has not ended, on a task that
// has not ended either; everything else on the list is there to be read, not acted on.

import type { ReactNode } from "react";
import { useTaskDependencies, type TaskDependencies as Dependencies } from "../core/reads";
import { statusLabel, t, tn } from "../core/i18n";
import { taskRef } from "../core/idref";
import { isClosed } from "../core/status";
import type { Status } from "../mock/types";
import { Icon, type IconName } from "./Icon";

type Linked = Dependencies["blockers"][number];

/** The mark a row carries, and the class that colours it and the status at the row's other end. */
function markOf(status: Status, holding: boolean): { icon: IconName; tone: string } {
  if (status === "done") return { icon: "check", tone: "deps__tone--done" };
  // Decided against: over like a finished one, but nothing was achieved, so it is not drawn as if it was.
  if (status === "rejected") return { icon: "close", tone: "muted" };
  return holding ? { icon: "blocked", tone: "step-stop" } : { icon: "circle", tone: "muted" };
}

function Section({ title, note, tasks, holds, onSelectTask }: {
  title: string;
  note: ReactNode;
  tasks: Linked[];
  /** Whether a task here that has not ended is what keeps the open one from starting. */
  holds: boolean;
  onSelectTask: (id: number) => void;
}) {
  return (
    <section className="deps">
      <div className="deps__h">
        <h3 className="deps__title">{title} {tasks.length}</h3>
        {note}
      </div>
      {tasks.map((task) => {
        const { icon, tone } = markOf(task.status, holds);
        return (
          <button type="button" className="deps__row" key={task.id} onClick={() => onSelectTask(task.id)}>
            <span className={`deps__mark ${tone}`}><Icon name={icon} /></span>
            <span className="deps__name">{task.name}</span>
            <span className="deps__ref">{task.ref ?? taskRef(task.id)}</span>
            <span className={`deps__status ${tone}`}>{statusLabel(task.status)}</span>
          </button>
        );
      })}
    </section>
  );
}

export function TaskDependencies({ taskId, status, onSelectTask }: {
  taskId: number;
  /** The open task's own status: once it has ended, nothing holds it back and nothing waits for it. */
  status: Status;
  onSelectTask: (id: number) => void;
}) {
  const deps = useTaskDependencies(taskId);
  if (!deps) return null;
  const { blockers, dependents } = deps;
  const ended = isClosed(status);
  const open = blockers.filter((b) => !isClosed(b.status)).length;
  const allEnded = <span className="deps__note deps__tone--done">{t("detail.depsAllEnded")}</span>;
  return (
    <>
      {blockers.length > 0 && (
        <Section
          title={t("detail.blockers")}
          note={open === 0
            ? allEnded
            : !ended && <span className="deps__note step-stop">{tn("detail.blockersOpen", open)}</span>}
          tasks={blockers}
          holds={!ended}
          onSelectTask={onSelectTask}
        />
      )}
      {dependents.length > 0 && (
        <Section
          title={t("detail.dependents")}
          note={dependents.every((d) => isClosed(d.status))
            ? allEnded
            : !ended && <span className="deps__note muted">{t("detail.dependentsWaiting")}</span>}
          tasks={dependents}
          holds={false}
          onSelectTask={onSelectTask}
        />
      )}
    </>
  );
}
