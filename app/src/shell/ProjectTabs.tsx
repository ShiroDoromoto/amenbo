import { type Layout, panesOf } from "../talk/layout";
import { inkOn, initialOf, MARK_COMPACT_PX, MARK_PX } from "./projectMark";
import type { Project } from "../mock/types";
import { Icon } from "../components/Icon";
import { useShrunkImage } from "../core/shrinkImage";
import { t, tf, tn } from "../core/i18n";

/**
 * The projects, down the edge of the face, as the tabs the whole screen is switched with
 * (`AMB-D-838`).
 *
 * **A project is the container and not a row inside one.** Panes belong to a project and folders are
 * bound to it, so a list of projects held inside one half of one of the columns beside the panes had
 * the top of the hierarchy drawn under the bottom of it. Here it is what the face is stood on: the
 * column is at the edge, everything else is inside it, and moving is one press.
 *
 * **It cannot be put away.** The two columns beside the panes each carry a way to close them, because
 * each is taking width from the thing the face is for. This one does not: a project is what every
 * other column here is about, so closing it would leave a reader with no way to say which project
 * they are in.
 *
 * **Compact is where the names go, not the tabs.** The tabs stay whatever happens; what folds away is
 * the width the names take, leaving the mark: the image the project was given, or the colour a person
 * gave it and the first character of what they called it (`./projectMark`). It is kept for the device
 * (`../talk/columns`) — it is how somebody likes to work rather than something one project's work
 * wants — and the control for it sits under the tabs rather than in the bar over the face, because it
 * is about this column alone and is pressed once and left.
 *
 * **An image, where the project has one.** A person can register one in the project's settings
 * (`AMB-D-838`, `AMB-D-839`), and it stands in the mark's place rather than beside it: the mark is
 * the whole of what a compact tab says about which project it is, and a picture next to a letter for
 * the same project would be saying it twice in the width there is for saying it once. Nothing is
 * registered for most projects and nothing has to be — the colour and the letter are what they keep.
 *
 * **How many panes are open, on the tab.** A project holds its own panes, and a tab that says only
 * which project it is leaves a reader to open each one to find out where the work is. The number is
 * the frames the project has (`panesOf`) — the places, not what is running in them: whether the
 * program in a frame is still working is not something this side can tell, and a badge that claimed
 * to know would be reading an AI's own word for it (`AMB-D-862`). It is drawn the way the task
 * face's sidebar draws its own counts, so the same project reads the same on both faces
 * (`AMB-D-848`), and in the neutral colour rather than the accent: the accent is the inbox saying
 * come and look, and a pane count is not asking for anything.
 *
 * **How many triggers are switched on, on the tab too** (`AMB-D-1275`). A trigger starts a run, and
 * the run opens a pane, whether or not anybody has the project open — so a project a reader is not in
 * can still put a pane in front of them. The count is the triggers switched on, those that start on a
 * condition included (`AMB-D-1276`), as core counts them for the CLI's `automation trigger-list`
 * (`AMB-D-1277`); this side does not count them again. It is a mark apart from the pane count — the
 * other corner, and the accent rather than the neutral colour — because it is not saying what is open
 * but what may open next, which is the thing a reader is asked to notice.
 *
 * **While every project's triggers are held, every mark says so** (`AMB-D-1275`). A hold is easy to
 * forget, and a reader who has forgotten it is left wondering why nothing starts. Each mark carries the
 * pause in its lower corner, in the heed colour the bar's chip and the banner under it wear, and the
 * trigger count stays: it is what will start again once the hold ends. Folded, the count moves to the
 * other lower corner so the two do not lie on each other.
 *
 * **The tabs scroll and the control does not.** A machine with a project for every folder it has ever
 * opened must not push the way back to the names off the bottom of the screen. What scrolls past the
 * top is a dot a reader cannot see, which is what the list of projects in the rail did before this
 * and is the price of the column being one press wide.
 */
export function ProjectTabs({
  layout, projects, triggers, held, compact, onCompact, onProject,
}: {
  /** Which project is being shown, and which panes are in each. */
  layout: Layout;
  /** The projects this machine knows, in the order the ledger keeps them. */
  projects: readonly Project[];
  /** How many triggers each project has switched on, by its id. A project not in it has none. */
  triggers: ReadonlyMap<number, number>;
  /** Whether every project's triggers are held (`automation trigger-pause --all-projects`). */
  held: boolean;
  compact: boolean;
  onCompact: (compact: boolean) => void;
  onProject: (project: number) => void;
}) {
  const fold = t(compact ? "face.tabsNamed" : "face.tabsCompact");

  return (
    <nav className={`ptabs${compact ? " ptabs--compact" : ""}`} aria-label={t("face.projects")}>
      <div className="ptabs__list">
        {projects.map((project) => {
          const shown = layout.project === project.id;
          // A project with no colour of its own has no ink either: the mark falls back to the face's
          // surface and its own text colour, which is readable in both themes.
          const ink = project.color ? inkOn(project.color) : null;
          // The image a person registered for the project, where there is one. It fills the mark, so
          // the colour is left off underneath it: a picture with somebody's colour showing through its
          // corners is the colour looking like part of the picture.
          const icon = project.icon;
          // The panes this project has open. Zero is not drawn: a project nobody has opened a
          // terminal in would otherwise carry a nought on every tab, which is a mark to read for
          // nothing.
          const panes = panesOf(layout, project.id).length;
          // The triggers it has switched on. Zero is not drawn either, for the same reason.
          const on = triggers.get(project.id) ?? 0;
          const startsOnItsOwn = tn("face.triggersOn", on);
          // The name is said whether or not it is drawn: compact, nothing on the tab names the
          // project, and a colour is not something a reader can be asked to read out. The counts
          // are said with it, because a label on the button is the whole of what is read out —
          // the badges inside it are never reached — and the numbers are half of what the tab says.
          let label = project.name;
          if (panes > 0) label = tf("face.tabPanes", { name: label, panes: tn("face.panes", panes) });
          if (on > 0) label = tf("face.tabPanes", { name: label, panes: startsOnItsOwn });
          if (held) label = tf("face.tabPanes", { name: label, panes: t("face.tabHeld") });
          return (
            <button
              key={project.id}
              className={`ptabs__tab${shown ? " ptabs__tab--on" : ""}${held ? " ptabs__tab--held" : ""}`}
              // Going to a project, the way the row of pages goes to a page: the one on the screen is
              // where the reader already is.
              aria-current={shown ? "page" : undefined}
              aria-label={label}
              title={project.name}
              onClick={() => onProject(project.id)}
            >
              <span className="ptabs__markat">
                <TabMark name={project.name} color={project.color} ink={ink} icon={icon} compact={compact} />
                {held && <span className="ptabs__held" aria-hidden="true">❚❚</span>}
              </span>
              {!compact && <span className="ptabs__name">{project.name}</span>}
              {panes > 0 && <span className="ptabs__count">{panes}</span>}
              {on > 0 && <span className="ptabs__triggers" title={startsOnItsOwn}>{on}</span>}
            </button>
          );
        })}
      </div>
      {/* Which way the arrow points is which way the column goes, and the words say the same thing:
          the control is small and is drawn where a reader is not looking, so what it does must be
          readable without pressing it to find out. The mark is the arrow run into the window's edge
          rather than a chevron (`AMB-D-848`) — a chevron is the disclosure pair and says a section is
          folded, where what this does is move a column between two widths. */}
      <button className="ptabs__fold" aria-label={fold} title={fold} onClick={() => onCompact(!compact)}>
        <Icon name={compact ? "foldRight" : "foldLeft"} />
      </button>
    </nav>
  );
}

/**
 * A project's mark on its tab: the image it was registered with, or the colour a person gave it with
 * the first character of its name written on it.
 *
 * It is a component of its own rather than part of the tab because a registered image is baked down
 * to this screen's pixels (`../core/shrinkImage`), and that is a hook — one per tab, which a loop
 * inside the list could not hold.
 */
function TabMark({ name, color, ink, icon, compact }: {
  name: string;
  color: string;
  /** The ink for the letter, or `null` where the colour could not be read. */
  ink: string | null;
  /** The registered image, or `null` where the project has none. */
  icon: string | null;
  /** Whether the names are folded away, which is what decides the size the mark is drawn at. */
  compact: boolean;
}) {
  // Folded, the mark is 40px rather than 24px (`AMB-D-942`), and the bake is asked for at the size
  // the stylesheet draws.
  const src = useShrunkImage(icon, compact ? MARK_COMPACT_PX : MARK_PX);
  return (
    <span
      className="ptabs__mark"
      style={src === null ? { background: color, ...(ink === null ? {} : { color: ink }) } : undefined}
      aria-hidden="true"
    >
      {src === null ? initialOf(name) : <img className="ptabs__icon" src={src} alt="" />}
    </span>
  );
}
