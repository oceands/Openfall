import React from "react";

export const BrandMark: React.FC<{ size?: number; wordmark?: boolean }> = ({
  size = 30,
  wordmark = true,
}) => (
  <span className="brand-lockup">
    <img src="/openfall.svg" width={size} height={size} alt={wordmark ? "" : "Openfall"} />
    {wordmark && <span>Openfall</span>}
  </span>
);
