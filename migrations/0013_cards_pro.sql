-- Pro 补签卡（2026-12-10）：makeup_cards.kind 允许 'pro'；每种卡每人同时只能持有一张未使用的。
-- 0007 建 kind 列时自动生成的 CHECK 约束名为 makeup_cards_kind_check。
ALTER TABLE makeup_cards DROP CONSTRAINT IF EXISTS makeup_cards_kind_check;
ALTER TABLE makeup_cards ADD CONSTRAINT makeup_cards_kind_check CHECK (kind IN ('normal', 'plus', 'pro'));
