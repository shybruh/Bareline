import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import type { Device } from "@/lib/mock"
import { cn } from "@/lib/utils"

/** Compact dropdown used all over the audio page. */
export function Pick({
  label,
  value,
  options,
  onChange,
  placeholder,
  className,
}: {
  label: string
  value: string
  options: Device[]
  onChange: (v: string) => void
  placeholder?: string
  className?: string
}) {
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger
        aria-label={label}
        className={cn(
          "h-6! min-w-0 gap-1 border-transparent bg-well px-1.5 text-xs *:data-[slot=select-value]:block *:data-[slot=select-value]:truncate dark:bg-well dark:hover:bg-muted [&_svg]:size-3",
          className
        )}
      >
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent position="popper" align="start" className="min-w-40">
        {options.map((o) => (
          <SelectItem
            key={o.id}
            value={o.id}
            disabled={o.missing}
            className="text-xs"
          >
            {o.name}
            {o.missing && " (unplugged)"}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}
