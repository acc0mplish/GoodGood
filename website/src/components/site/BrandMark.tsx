"use client";
import { useEffect, useRef, useState } from "react";
import { withBase } from "@/lib/paths";

// The header mark rests on the app icon, the image the documentation header uses.
// A GG wave runs one lap (3.2 s) after the page loads and again when the brand link
// is hovered or focused. The animated SVG is mounted only for that lap, so its SMIL
// timeline costs nothing at rest, and it is fetched after the page has loaded.
// Reduced motion keeps the static icon.
const LAP = 3200;
const WAVE = "/assets/goodgood-gg-wave.svg";
const REDUCED = "(prefers-reduced-motion: reduce)";

// Elements that show the same URL share one SVG timeline, so a replay from the same
// src resumes mid-lap. Each lap therefore shows the markup as a data URL whose
// trailing comment differs per lap; the file itself is fetched once.
let markup: Promise<string> | undefined;
const loadMarkup = () =>
  (markup ??= fetch(withBase(WAVE)).then((response) => {
    if (!response.ok) throw Error("wave " + response.status);
    return response.text();
  }));

export function BrandMark() {
  const ref = useRef<HTMLImageElement>(null);
  const [lap, setLap] = useState<string | null>(null);
  const laps = useRef(0);
  const timer = useRef(0);
  const busy = useRef(false);
  // The lap runs from the moment its image has loaded, not from the request.
  const landed = () => {
    timer.current = window.setTimeout(() => {
      timer.current = 0;
      busy.current = false;
      setLap(null);
    }, LAP);
  };
  const stop = () => {
    busy.current = false;
    setLap(null);
  };
  useEffect(() => {
    const link = ref.current?.closest("a");
    const wave = () => {
      if (busy.current || !link || matchMedia(REDUCED).matches) return;
      busy.current = true;
      loadMarkup().then(
        (svg) => setLap("data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg + "<!--" + ++laps.current + "-->")),
        stop,
      );
    };
    if (document.readyState === "complete") wave();
    else addEventListener("load", wave, { once: true });
    link?.addEventListener("pointerenter", wave);
    link?.addEventListener("focus", wave);
    return () => {
      removeEventListener("load", wave);
      link?.removeEventListener("pointerenter", wave);
      link?.removeEventListener("focus", wave);
      clearTimeout(timer.current);
    };
  }, []);
  // A new element for each lap, with its own URL, is what restarts the animation.
  return lap ? (
    <img key="wave" ref={ref} src={lap} width={22} height={22} alt="" onLoad={landed} onError={stop} />
  ) : (
    <img key="app" ref={ref} src={withBase("/assets/goodgood-app-64.png")} width={22} height={22} alt="" />
  );
}
