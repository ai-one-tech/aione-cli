/**
 * Format an elapsed duration as `Xd Yh Zm Ss` style components.
 *
 * The unit labels are passed in so callers can localize via the i18n
 * catalog (e.g. `天`, `小时`, `分`, `秒`). Negative / NaN inputs are
 * clamped to zero so we never render "已运行 -3 分".
 */
export interface DurationPart {
  value: number
  unit: string
}

export interface DurationParts {
  days: DurationPart | null
  hours: DurationPart | null
  minutes: DurationPart | null
  seconds: DurationPart
}

export function durationParts(
  elapsedMs: number,
  units: { days: string; hours: string; minutes: string; seconds: string },
): DurationParts {
  const safeMs = Number.isFinite(elapsedMs) && elapsedMs > 0 ? elapsedMs : 0
  const totalSeconds = Math.floor(safeMs / 1000)
  const days = Math.floor(totalSeconds / 86_400)
  const hours = Math.floor((totalSeconds - days * 86_400) / 3600)
  const minutes = Math.floor((totalSeconds - days * 86_400 - hours * 3600) / 60)
  const seconds = totalSeconds - days * 86_400 - hours * 3600 - minutes * 60

  return {
    days: days > 0 ? { value: days, unit: units.days } : null,
    hours: hours > 0 ? { value: hours, unit: units.hours } : null,
    minutes: minutes > 0 ? { value: minutes, unit: units.minutes } : null,
    seconds: { value: seconds, unit: units.seconds },
  }
}

/**
 * Render the elapsed duration into a single localized string. Days / hours /
 * minutes are omitted when zero; seconds are always shown — e.g.
 * `5 秒`, `1 分 5 秒`, `3 小时 12 分 5 秒`, `1 天 4 小时 5 分 5 秒`.
 */
export function formatDuration(
  elapsedMs: number,
  units: { days: string; hours: string; minutes: string; seconds: string },
): string {
  const parts = durationParts(elapsedMs, units)
  const segments: DurationPart[] = []
  if (parts.days) segments.push(parts.days)
  if (parts.hours) segments.push(parts.hours)
  if (parts.minutes) segments.push(parts.minutes)
  segments.push(parts.seconds)
  return segments.map((part) => `${part.value} ${part.unit}`).join(' ')
}