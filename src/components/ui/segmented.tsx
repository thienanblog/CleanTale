// A single-choice segmented control (Radix ToggleGroup) for short option sets such as theme or language.
import * as React from "react";
import { ToggleGroup } from "radix-ui";
import { segmentItem, segmentList } from "@/components/ui/tabs";

export function Segmented<T extends string>(props: {
  value: T;
  onChange: (value: T) => void;
  options: { value: T; label: string; icon?: React.ReactNode }[];
  label: string;
}) {
  return (
    <ToggleGroup.Root
      type="single"
      value={props.value}
      onValueChange={(v) => v && props.onChange(v as T)}
      aria-label={props.label}
      className={segmentList}
    >
      {props.options.map((o) => (
        <ToggleGroup.Item key={o.value} value={o.value} className={segmentItem}>
          {o.icon}
          {o.label}
        </ToggleGroup.Item>
      ))}
    </ToggleGroup.Root>
  );
}
