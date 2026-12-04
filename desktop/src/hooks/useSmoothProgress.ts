import { useEffect, useRef, useState } from "react";
import type { ScanProgress } from "../types";

const MAX_ACTIVE_PCT = 96;

/**
 * 自然动态重分配进度引擎（60fps rAF）：
 * 1. 不弹射：上一阶段结束时，不强行补冲到预设节点，而是以当前真实位置作为起点，
 *    把剩余视觉空间按权重自然匀给后续阶段；
 * 2. 不强推：每一阶段以温和速度巡航至本段约 68% 后柔和减速并自然停泊，
 *    慢阶段允许安静等待，不再假装被强行推着挪动；
 * 3. 绝不提前到 100%，也绝不卡在 99%（进行中硬上限 96%）；
 * 4. 全部完成后从当前位置柔和滑满 100%。
 */
export function useSmoothProgress(
  active: boolean,
  finishing: boolean,
  progress: ScanProgress | null
): number {
  const [pct, setPct] = useState(0);
  const currentRef = useRef(0);
  const stageKeyRef = useRef<string | null>(null);
  const segmentRef = useRef({
    target: 14,
    speed: 0.45,
  });

  useEffect(() => {
    if (!active && !finishing) {
      currentRef.current = 0;
      stageKeyRef.current = null;
      segmentRef.current = { target: 14, speed: 0.45 };
      setPct(0);
      return;
    }

    if (!progress || finishing) return;

    const key = `${progress.stage}:${progress.done_steps}:${Math.round(progress.start_pct)}`;
    if (stageKeyRef.current === key) return;
    stageKeyRef.current = key;

    const cur = currentRef.current;
    const rawStart = Number.isFinite(progress.start_pct) ? progress.start_pct : 0;
    const rawEnd = Number.isFinite(progress.end_pct)
      ? progress.end_pct
      : Math.min(100, rawStart + 18);

    // 后端细粒度实时汇报时，直接柔和追踪真实区间，兼顾不弹射与不卡顿
    const baseline = Math.max(cur, Math.min(MAX_ACTIVE_PCT, rawStart));
    const span = Math.max(0, Math.min(MAX_ACTIVE_PCT, rawEnd) - baseline);
    const cruiseFraction = rawEnd >= 98 ? 0.85 : 0.78;
    const target = Math.min(MAX_ACTIVE_PCT, baseline + span * cruiseFraction);

    segmentRef.current = {
      target: Math.max(cur, target),
      speed: span > 18 ? 0.65 : 1.15,
    };
  }, [active, finishing, progress]);

  useEffect(() => {
    if (!active && !finishing) return;

    let rafId = 0;
    let lastTs = performance.now();

    const tick = (now: number) => {
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;

      const cur = currentRef.current;
      let next = cur;

      if (finishing) {
        const gap = 100 - cur;
        next = gap < 0.2 ? 100 : cur + gap * (1 - Math.exp(-11 * dt));
      } else {
        const { target, speed } = segmentRef.current;
        const gap = target - cur;
        if (gap > 0.25) {
          // 柔和减速趋近本段巡航点，接近时自动平滑停稳
          const maxStep = 9.5 * dt; // 限制峰值速度，杜绝猛冲感
          const step = Math.min(maxStep, gap * (1 - Math.exp(-speed * dt)));
          next = Math.min(target, cur + step);
        } else if (gap > 0) {
          // 抵达巡航点后从容停泊，不再强行推送
          next = target;
        }
      }

      if (next < cur) next = cur;
      if (Math.abs(next - cur) > 0.0005) {
        currentRef.current = next;
        setPct(next);
      }

      if (!(finishing && next >= 100)) {
        rafId = requestAnimationFrame(tick);
      }
    };

    rafId = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(rafId);
  }, [active, finishing]);

  return pct;
}
