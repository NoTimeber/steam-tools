-- ECO 扫货的监控列表。整表替换,position 保持顺序。
-- (C5 扫货已删除;版本 3 建的 c5_watch_items / c5_purchases 留着不动,旧的购买流水还在)
CREATE TABLE eco_watch_items (
    name       TEXT PRIMARY KEY,
    position   INTEGER NOT NULL,
    max_price  REAL NOT NULL,
    max_qty    INTEGER NOT NULL,
    max_spend  REAL NOT NULL DEFAULT 0,
    game_id    INTEGER NOT NULL DEFAULT 730,
    updated_at TEXT NOT NULL
);

-- ECO 购买流水。数量和预算上限都从这里累计,重启不清零。时间都是毫秒。
CREATE TABLE eco_purchases (
    merchant_no      TEXT PRIMARY KEY,
    ts               INTEGER NOT NULL,
    name             TEXT NOT NULL,
    goods_num        TEXT NOT NULL DEFAULT '',
    price            REAL NOT NULL,
    status           TEXT NOT NULL,
    order_no         TEXT,
    actual_pay       REAL,
    order_state      INTEGER,
    order_state_name TEXT,
    checked_at       INTEGER NOT NULL DEFAULT 0,
    error            TEXT
);
CREATE INDEX idx_eco_purchases_status ON eco_purchases (status);
