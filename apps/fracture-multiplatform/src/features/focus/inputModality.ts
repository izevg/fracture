import { useEffect, useRef, type MutableRefObject } from "react";

export type InputModality = "pointer" | "keyboard";

/**
 * Tracks whether the last user input was pointer/touch or keyboard/D-pad.
 * Capture-phase document listeners so nothing can swallow the signal.
 */
export function useInputModality(): MutableRefObject<InputModality> {
  const modality = useRef<InputModality>("pointer");
  useEffect(() => {
    const onPointer = () => {
      modality.current = "pointer";
    };
    const onKey = (event: KeyboardEvent) => {
      // Soft-keyboard / IME composition is typing, not D-pad.
      if (event.isComposing || event.key === "Unidentified" || event.keyCode === 229) {
        return;
      }
      modality.current = "keyboard";
    };
    document.addEventListener("pointerdown", onPointer, true);
    document.addEventListener("touchstart", onPointer, true);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onPointer, true);
      document.removeEventListener("touchstart", onPointer, true);
      document.removeEventListener("keydown", onKey, true);
    };
  }, []);
  return modality;
}
