import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowLeft, CameraOff } from "lucide-react";

import { useBackHandler } from "../../src/lib/useBackHandler";
import styles from "./Scanner.module.css";

/** The side of the square that is read, in dots. */
const SIDE = 720;
/** Between two readings, so the phone does something else as well. */
const REST = 150;

/**
 * The camera, until it has seen a picture that pairs with a computer.
 *
 * What is read is the square on the screen and no more, and it goes nowhere
 * but the app's own core.
 */
export default function Scanner({
  onFound,
  onClose,
}: {
  onFound: (link: string) => void;
  onClose: () => void;
}) {
  const video = useRef<HTMLVideoElement>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [other, setOther] = useState(false);
  const found = useRef(onFound);
  found.current = onFound;
  useBackHandler(true, onClose, "overlay");

  useEffect(() => {
    let over = false;
    let camera: MediaStream | undefined;

    async function look() {
      camera = await navigator.mediaDevices.getUserMedia({
        video: { facingMode: "environment", width: { ideal: 1920 }, height: { ideal: 1080 } },
      });
      const seen = video.current;
      if (over || !seen) return;
      seen.srcObject = camera;
      await seen.play();

      const canvas = new OffscreenCanvas(SIDE, SIDE);
      const draw = canvas.getContext("2d", { willReadFrequently: true })!;
      while (!over) {
        // The middle of the picture, which is what the square shows of it.
        const side = Math.min(seen.videoWidth, seen.videoHeight);
        const [left, top] = [(seen.videoWidth - side) / 2, (seen.videoHeight - side) / 2];
        draw.drawImage(seen, left, top, side, side, 0, 0, SIDE, SIDE);
        const text = await invoke<string | null>("read_picture", {
          grey: grey(draw.getImageData(0, 0, SIDE, SIDE).data),
          width: SIDE,
        });
        if (over) return;
        if (text && /^geode:\/\/manage\b/i.test(text)) {
          found.current(text);
          return;
        }
        setOther(text !== null);
        await new Promise((rest) => setTimeout(rest, REST));
      }
    }

    look().catch((e: unknown) => {
      if (over) return;
      const refused = e instanceof DOMException && e.name === "NotAllowedError";
      setProblem(
        refused
          ? "Geode may not use the camera. Allow it in Android's settings for this app, or go back and paste the link."
          : "The camera did not start. Go back and paste the link instead.",
      );
    });
    return () => {
      over = true;
      camera?.getTracks().forEach((track) => track.stop());
    };
  }, []);

  return (
    <div className={styles.scanner}>
      <header className={styles.top}>
        <button className="btn btn-ghost btn-icon" onClick={onClose} aria-label="Back">
          <ArrowLeft size={18} />
        </button>
        <h1>Scan the picture</h1>
      </header>
      {problem ? (
        <div className={styles.problem}>
          <CameraOff size={28} />
          <p>{problem}</p>
        </div>
      ) : (
        <>
          {/* The poster is one clear dot, in place of Android's own big play sign. */}
          <video
            ref={video}
            className={styles.video}
            poster="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"
            muted
            playsInline
          />
          <p className={styles.say} role="status">
            {other
              ? "That is another kind of picture. Look for the one Geode shows for pairing."
              : "Hold the phone so the picture on the computer fills the square."}
          </p>
        </>
      )}
    </div>
  );
}

/** One byte for each dot, in base64, from four. */
function grey(dots: Uint8ClampedArray): string {
  const out = new Uint8Array(dots.length / 4);
  for (let i = 0; i < out.length; i++) {
    const at = i * 4;
    out[i] = (dots[at] * 77 + dots[at + 1] * 150 + dots[at + 2] * 29) >> 8;
  }
  let text = "";
  for (let i = 0; i < out.length; i += 0x8000) {
    text += String.fromCharCode(...out.subarray(i, i + 0x8000));
  }
  return btoa(text);
}
