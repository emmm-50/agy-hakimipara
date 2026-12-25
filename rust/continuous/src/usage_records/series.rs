use super::*;

#[derive(Default, Clone)]
struct Bin {
    counts: Counts,
    money: Money,
    keys: Vec<String>,
}

pub(super) struct Chart {
    now: i64,
    hours: f64,
    width: i64,
    start: i64,
    end: i64,
    bins: Vec<Bin>,
    off_tokens: f64,
    off: Money,
}

impl Chart {
    pub(super) fn new(input: &Value, now: i64) -> Self {
        let hours = bounded(input.get("hours"), 24., 1., 2160.);
        let max = bounded(
            input.get("maxBuckets").or_else(|| input.get("buckets")),
            48.,
            6.,
            120.,
        );
        let window = hours * 3_600_000.;
        let width = [5, 15, 30, 60, 120, 180, 360, 720, 1440, 2880, 10080]
            .into_iter()
            .map(|m: i64| m * 60_000)
            .find(|&w| window / w as f64 <= max)
            .unwrap_or(604_800_000);
        let end = (now / width + 1) * width;
        let count = (window / width as f64).ceil() as usize;
        let start = end - count as i64 * width;
        Self {
            now,
            hours,
            width,
            start,
            end,
            bins: vec![Bin::default(); count],
            off_tokens: 0.,
            off: Money::default(),
        }
    }
    pub(super) fn render(self) -> Value {
        let mut all = self.off.clone();
        let mut total = Money::default();
        let mut counts = Counts::default();
        for b in &self.bins {
            counts.add(&b.counts);
            total.merge(&b.money);
        }
        all.merge(&total);
        let mut busiest = Value::Null;
        let mut rows = vec![];
        for (i, b) in self.bins.iter().enumerate() {
            let t = self.start + i as i64 * self.width;
            let mut row = b.counts.buckets();
            b.money.write(&mut row);
            row["t"] = t.into();
            row["turns"] = b.counts.turns.into();
            row["steps"] = b.counts.turns.into();
            row["tokens"] = num_json(b.counts.tokens());
            row["keys"] = json!(b.keys);
            if b.counts.turns == 0 {
                if let Some(currency) = all.currency() {
                    row["tier"] = if price::peak(currency, t) {
                        "peak"
                    } else {
                        "off"
                    }
                    .into();
                }
            }
            if total.currency().is_some()
                && row["cost"].as_f64().unwrap_or_default()
                    > busiest["cost"].as_f64().unwrap_or_default()
            {
                busiest = json!({"t":t,"cost":row["cost"],"tokens":row["tokens"]});
            }
            rows.push(row);
        }
        let mut totals =
            json!({"tokens":num_json(counts.tokens()),"turns":counts.turns,"steps":counts.turns});
        total.write(&mut totals);
        let mut off = json!({});
        self.off.write(&mut off);
        let mut result = json!({"ok":true,"generatedAt":self.now,"hours":num_json(self.hours),"bucketMs":self.width,"from":self.start,"to":self.end,
            "buckets":rows,"totals":totals,"busiest":busiest,"countedSamples":counts.turns,
            "offChartTokens":num_json(self.off_tokens),"offChartCost":off["cost"],"offChart":off});
        all.write(&mut result);
        result
    }
}

pub(super) fn run(input: &Value, db: &Connection, key: &str, now: i64) -> Result<Value> {
    let mut chart = Chart::new(input, now);
    grouped(
        db,
        key,
        chart.start,
        chart.end,
        chart.width,
        |idx, counts, money| {
            if idx < 0 {
                chart.off_tokens += counts.tokens();
                chart.off.merge(&money);
            } else {
                let bin = &mut chart.bins[idx as usize];
                bin.counts.add(&counts);
                bin.money.merge(&money);
                if bin.keys.is_empty() {
                    bin.keys.push(key.to_owned());
                }
            }
        },
    )?;
    Ok(chart.render())
}

pub(super) fn merge(rows: &[Value]) -> Value {
    let Some(first) = rows.first() else {
        return json!({"ok":false,"error":"missing_series_window"});
    };
    let mut chart = Chart {
        now: first["generatedAt"].as_i64().unwrap_or_default(),
        hours: first["hours"].as_f64().unwrap_or_default(),
        width: first["bucketMs"].as_i64().unwrap_or_default(),
        start: first["from"].as_i64().unwrap_or_default(),
        end: first["to"].as_i64().unwrap_or_default(),
        bins: vec![Bin::default(); first["buckets"].as_array().map_or(0, Vec::len)],
        off_tokens: 0.,
        off: Money::default(),
    };
    for row in rows {
        if row["from"] != first["from"]
            || row["to"] != first["to"]
            || row["bucketMs"] != first["bucketMs"]
        {
            return json!({"ok":false,"error":"inconsistent_series"});
        }
        chart.off_tokens += row["offChartTokens"].as_f64().unwrap_or_default();
        chart.off.merge(&Money::read(&row["offChart"]));
        for (dst, src) in chart
            .bins
            .iter_mut()
            .zip(row["buckets"].as_array().into_iter().flatten())
        {
            dst.counts.add(&Counts::from_json(
                src,
                src["turns"].as_i64().unwrap_or_default(),
            ));
            dst.money.merge(&Money::read(src));
            dst.keys.extend(
                src["keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
        }
    }
    chart.render()
}
