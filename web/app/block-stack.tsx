"use client";

import { useEffect, useRef, useState } from "react";

type Context = CanvasRenderingContext2D;
type Point = [number, number];
type Palette = { face: string[]; edge: string[] };

const graphite: Palette = {
  face: ["#9b9d9e", "#525557", "#383a3d", "#15171a", "#38393b"],
  edge: ["#080909", "#444649", "#252629", "#101113", "#343537", "#727476", "#38393c", "#131315", "#090a0a", "#242528", "#111112"],
};
const alloy: Palette = {
  face: ["#ececea", "#929290", "#eeeeec", "#979799", "#fafaf9"],
  edge: ["#5c5e60", "#c3c4c5", "#f9fafb", "#a9a9a8", "#c9caca", "#ffffff", "#e4e5e4", "#848687", "#626365", "#a4a5a7", "#393b3d"],
};
const amber: Palette = {
  face: ["#fb5a01", "#ffa320", "#fa4700", "#ff6805", "#ffdf79"],
  edge: ["#d73600", "#ff6300", "#ff9210", "#ff4e00", "#ff8215", "#fff4ae", "#ff951a", "#ff5100", "#dc3600", "#ff6c02", "#bd2d02"],
};
const layers = [graphite, graphite, alloy, amber, amber, graphite, graphite];
const w = 157, d = 132, r = 25;
const pi = Math.PI;

// Orthographic camera around Y. The planar faces and their markings share
// one local coordinate system. A rounded profile joins the two elevations.
function render(ctx: Context, yaw: number, pitch: number, gap: number, drift: number, size: number, symbol: string) {
  const s = Math.sin(yaw), c = Math.cos(yaw), p = Math.sin(pitch), h = Math.cos(pitch);
  function project(x: number, z: number): Point {
    return [c * x - s * z, (s * x + c * z) * p];
  }
  const profile: Point[] = [];
  function arc(x: number, z: number, from: number, to: number) {
    for (let i = 0; i <= 12; i++) {
      const a = from + (to - from) * i / 12;
      profile.push(project(x + Math.cos(a) * r, z + Math.sin(a) * r));
    }
  }
  arc(-w + r, d - r, pi - yaw, pi / 2);
  arc(w - r, d - r, pi / 2, 0);
  arc(w - r, -d + r, 0, -yaw);
  const left = profile[0][0], right = -left;
  const corner = (project(w - r, d - r)[0] - left) / (right - left);
  function edge(offset: number, reverse = false) {
    for (let i = 0; i < profile.length; i++) {
      const [x, y] = profile[reverse ? profile.length - 1 - i : i];
      ctx.lineTo(x, y + offset);
    }
  }
  function bevel(offset: number, color: string, thickness = 1) {
    ctx.beginPath();
    edge(offset);
    ctx.lineWidth = thickness;
    ctx.strokeStyle = color;
    ctx.stroke();
  }
  function contactShadow(width: number, height: number, alpha: number) {
    ctx.save();
    ctx.scale(width, height);
    const light = ctx.createRadialGradient(0, 0, 0, 0, 0, 1);
    light.addColorStop(0, "rgba(34,32,29," + alpha + ")");
    light.addColorStop(.55, "rgba(52,49,45," + alpha * .38 + ")");
    light.addColorStop(1, "rgba(68,65,58,0)");
    ctx.fillStyle = light;
    ctx.fillRect(-1, -1, 2, 2);
    ctx.restore();
  }
  ctx.clearRect(-320, -290, 640, 580);
  ctx.save();
  ctx.translate(13, gap * 3 * h + 29);
  contactShadow(297, 96, .34);
  contactShadow(203, 78, .58);
  ctx.restore();

  layers.forEach((material, index) => {
    const top = index === layers.length - 1;
    const thickness = (top || index === 0 ? 29 : 23) * h;
    ctx.save();
    ctx.translate(0, (3 - index) * gap * h + drift - thickness / 2);
    const sheen = ctx.createLinearGradient(left, 0, right, 0);
    [0, .02, .08, corner - .1, corner - .035, corner - .006, corner + .022,
      corner + .07, .88, .98, 1].forEach((stop, i) => sheen.addColorStop(stop, material.edge[i]));
    ctx.beginPath();
    edge(0);
    edge(thickness, true);
    ctx.closePath();
    ctx.fillStyle = sheen;
    ctx.fill();
    bevel(thickness, "#0006", 1.2);
    bevel(thickness - 1.6, "#fff2", 1.1);
    if (material === amber) {
      bevel(3, "#fff6");
      bevel(thickness - 5, "#b6250055", 3);
      bevel(thickness - 3, "#ffcd43", 1.5);
    }
    // Machined horizontal fluting and calibration ticks on the exposed faces.
    ctx.save();
    ctx.transform(c, s * p, 0, h, -s * d, c * p * d);
    if (material === alloy || index === 1) {
      for (let i = 0; i < 77; i++) {
        const length = i % 10 === 0 ? 12 : 7;
        ctx.fillStyle = material === alloy ? "#57595b99" : "#000d";
        ctx.fillRect(-116 + 3 * i, 5, 1.25, length);
        ctx.fillStyle = "#ffffff55";
        ctx.fillRect(-114.75 + 3 * i, 5, .8, length);
      }
    }
    if (top) {
      ctx.fillStyle = "#ededea";
      ctx.font = "bold 10px monospace";
      ctx.fillText("BRK  /  01", -119, 18);
      ctx.fillStyle = "#ff6020";
      ctx.fillRect(99, 11, 16, 5);
      ctx.fillStyle = "#ffbf93";
      ctx.fillRect(100, 12, 14, 1.5);
    }
    ctx.restore();
    ctx.save();
    ctx.transform(-s, c * p, 0, h, c * w, s * p * w);
    if (index === 5 || index === 0 || top) {
      for (let n = 0; n < (top ? 8 : 34); n++) {
        ctx.fillStyle = "#030405";
        ctx.fillRect(91 - n * 4, 5, 2.1, top ? 17 : 12);
        ctx.fillStyle = "#fff3";
        ctx.fillRect(90 - n * 4, 5, 1, top ? 17 : 12);
      }
    }
    ctx.restore();

    ctx.save();
    ctx.transform(c, s * p, -s, c * p, 0, 0);
    ctx.beginPath();
    ctx.roundRect(-w, -d, w * 2, d * 2, r);
    const paint = ctx.createLinearGradient(-w, -d, w, d * .6);
    material.face.forEach((color, i) => paint.addColorStop(i / (material.face.length - 1), color));
    ctx.fillStyle = paint;
    ctx.fill();
    ctx.clip();
    if (!top) {
      contactShadow(220, 195, .94);
    } else {
      // Fine brushed finish, etched registration marks, and the Broker mark.
      ctx.lineWidth = 2;
      ctx.strokeStyle = "#ffffff2a";
      ctx.stroke();
      for (let i = -d; i < d; i += 2) {
        ctx.fillStyle = i % 3 ? "#ffffff08" : "#0000000b";
        ctx.fillRect(-w, i, w * 2, .7);
      }
      ctx.beginPath();
      ctx.roundRect(-w + 10, -d + 10, w * 2 - 20, d * 2 - 20, r - 7);
      ctx.lineWidth = 1.2;
      ctx.strokeStyle = "#ffffff44";
      ctx.stroke();
      ctx.fillStyle = "#e4e3df";
      for (const x of [-128, 128]) {
        for (const z of [-103, 103]) {
          ctx.fillRect(x - 5, z - 1, 10, 2);
          ctx.fillRect(x - 1, z - 5, 2, 10);
        }
      }
      ctx.fillStyle = "#f1f0ea";
      ctx.translate(-57, -56);
      ctx.scale(4, 4);
      ctx.fill(new Path2D("M3 2H28L23 10H3ZM3 13H30L25 21H3ZM3 24H23L18 30H3Z"));
      ctx.scale(.25, .25);
      ctx.fillStyle = "#cccac5";
      ctx.font = "11px monospace";
      ctx.fillText(size.toLocaleString("en-US") + "  " + symbol, 68, 160);
    }
    ctx.restore();
    bevel(0, "#fff7", 1.1);
    bevel(1.5, "#fff2");
    ctx.restore();
  });
}

export function BlockStack({ size, symbol }: { size: number; symbol: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [paused, setPaused] = useState(false);
  const target = useRef({ size, symbol, x: 0, y: 0, paused: false });
  const wake = useRef(() => {});

  useEffect(() => {
    target.current.size = size;
    target.current.symbol = symbol;
    target.current.paused = paused;
    wake.current();
  }, [size, symbol, paused]);

  useEffect(() => {
    const el = canvas.current;
    const ctx = el?.getContext("2d");
    if (!el || !ctx) return;
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    let id = 0, last = 0, clock = 0, visible = true;
    let yaw = .68, pitch = .47, gap = 32;
    function queue() {
      if (!id && visible && !document.hidden) id = requestAnimationFrame(draw);
    }
    function draw(now: number) {
      id = 0;
      const step = Math.max(0, Math.min(50, now - last));
      last = now;
      const { size, symbol, x, y, paused } = target.current;
      const still = motion.matches || paused;
      if (!still) clock += step / 1000;
      const ease = still ? 1 : 1 - Math.exp(-step / 155);
      yaw += (.66 + Math.sin(clock * .65) * .126 + (still ? 0 : x * .22) - yaw) * ease;
      pitch += (.48 + Math.cos(clock * .55) * .032 + (still ? 0 : y * .088) - pitch) * ease;
      gap += (32 + 18 * Math.sqrt(size / 5000) + Math.sin(clock * 1.12) * 2.8 - gap) * ease;
      render(ctx!, yaw, pitch, gap, Math.sin(clock * 1.12) * 4 - 10, size, symbol);
      if (!still) queue();
    }
    function resize() {
      const scale = Math.min(el!.clientWidth * (window.devicePixelRatio || 1) / 640, 2.5);
      el!.width = Math.round(640 * scale);
      el!.height = Math.round(580 * scale);
      ctx!.setTransform(scale, 0, 0, scale, el!.width / 2, el!.height / 2);
      // Resizing the canvas clears it, including while the stack is paused.
      render(ctx!, yaw, pitch, gap, Math.sin(clock * 1.12) * 4 - 10, target.current.size, target.current.symbol);
    }
    wake.current = queue;
    const resizeObserver = new ResizeObserver(resize);
    resizeObserver.observe(el);
    const view = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      if (visible) queue();
    });
    view.observe(el);
    motion.addEventListener("change", queue);
    document.addEventListener("visibilitychange", queue);
    resize();
    return () => {
      wake.current = () => {};
      cancelAnimationFrame(id);
      view.disconnect();
      resizeObserver.disconnect();
      motion.removeEventListener("change", queue);
      document.removeEventListener("visibilitychange", queue);
    };
  }, []);

  return <div className="stack">
    <canvas ref={canvas} width="640" height="580" aria-hidden="true"
      onPointerMove={e => {
        const box = e.currentTarget.getBoundingClientRect();
        target.current.x = (e.clientX - box.left) * 2 / box.width - 1;
        target.current.y = (e.clientY - box.top) * 2 / box.height - 1;
      }}
      onPointerLeave={() => { target.current.x = target.current.y = 0; }} />
    <button className="motion" aria-label={paused ? "Play animation" : "Pause animation"} onClick={() => setPaused(!paused)}>
      <svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <path d={paused ? "M3 1L15 8L3 15Z" : "M3 1H6V15H3ZM10 1H13V15H10Z"} />
      </svg>
    </button>
  </div>;
}
