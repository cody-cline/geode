import SandboxSetting from "./SandboxSetting";

import type { Instance } from "../lib/types";
import viewStyles from "../views/ServerView.module.css";

/**
 * `SandboxSetting` for a game, with what a game's sandbox does not stop. A
 * server has no screen and no microphone, so none of this is true of one.
 *
 * The microphone is not folded away with the rest: whoever wants to talk to
 * their friends has to find it, and has never heard of a sandbox.
 */
export default function GameSandboxSetting({
  instance,
  allowed,
  onChange,
  microphone,
  onMicrophone,
}: {
  instance: Instance;
  allowed: boolean;
  onChange: (allowed: boolean) => void;
  microphone: boolean;
  onMicrophone: (allowed: boolean) => void;
}) {
  return (
    <>
      {/* With no sandbox there is nothing to keep it from the game. */}
      {instance.sandboxHasMicrophone && !instance.sandboxMissing && !allowed && (
        <label className={viewStyles.settingToggle} style={{ marginTop: 12 }}>
          <input
            type="checkbox"
            checked={microphone}
            onChange={(e) => onMicrophone(e.target.checked)}
          />
          <span>
            <strong>Let this game use the microphone</strong>
            <span className={viewStyles.settingWhy}>
              Voice chat mods need it. While it is off, no mod can listen. Takes
              effect next start.
            </span>
          </span>
        </label>
      )}
      <SandboxSetting
        what="game"
        missing={instance.sandboxMissing}
        allowed={allowed}
        onChange={onChange}
        isNew={instance.sandboxIsNew}
      >
        <p className="hint">
          {instance.sandboxHasMicrophone
            ? "A bad mod could still use the internet and your Minecraft session, and on many desktops see what you type in other programs."
            : "A bad mod could still use the internet and your Minecraft session. Voice chat mods cannot hear you in it yet."}{" "}
          To let the game use one more folder, put a link to it in the
          game&rsquo;s folder.
        </p>
      </SandboxSetting>
    </>
  );
}
