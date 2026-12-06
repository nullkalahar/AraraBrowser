//! `TimeRanges`: intervalos `[início, fim)` ordenados e sem sobreposição.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeRanges {
    ranges: Vec<(f64, f64)>,
}

impl TimeRanges {
    pub fn new() -> Self {
        Self::default()
    }

    /// A partir de intervalos quaisquer: ordena e junta os que se tocam ou
    /// têm uma folga de até `tolerance` segundos entre si.
    pub fn from_unsorted(mut ranges: Vec<(f64, f64)>, tolerance: f64) -> Self {
        ranges.retain(|(s, e)| e > s);
        ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<(f64, f64)> = Vec::with_capacity(ranges.len());
        for (s, e) in ranges {
            match out.last_mut() {
                Some(last) if s <= last.1 + tolerance => last.1 = last.1.max(e),
                _ => out.push((s, e)),
            }
        }
        Self { ranges: out }
    }

    pub fn as_slice(&self) -> &[(f64, f64)] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    pub fn start(&self, i: usize) -> Option<f64> {
        self.ranges.get(i).map(|r| r.0)
    }

    pub fn end(&self, i: usize) -> Option<f64> {
        self.ranges.get(i).map(|r| r.1)
    }

    /// Maior fim (o "highest end time" da especificação).
    pub fn highest_end(&self) -> Option<f64> {
        self.ranges.last().map(|r| r.1)
    }

    pub fn contains(&self, t: f64) -> bool {
        self.ranges.iter().any(|&(s, e)| t >= s && t < e)
    }

    /// Interseção, usada para o `buffered` de várias faixas.
    pub fn intersect(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < self.ranges.len() && j < other.ranges.len() {
            let (a0, a1) = self.ranges[i];
            let (b0, b1) = other.ranges[j];
            let (s, e) = (a0.max(b0), a1.min(b1));
            if e > s {
                out.push((s, e));
            }
            if a1 < b1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        Self { ranges: out }
    }

    /// União, usada para o `buffered` do `MediaSource` depois do
    /// `endOfStream()`, quando cada faixa vai até o fim mais alto.
    pub fn union(&self, other: &Self) -> Self {
        let mut all = self.ranges.clone();
        all.extend_from_slice(&other.ranges);
        Self::from_unsorted(all, 0.0)
    }

    /// Estende o último intervalo até `end` (especificação: no estado
    /// "ended", o último intervalo de cada faixa vai até o fim mais alto).
    pub fn extend_last_to(&mut self, end: f64) {
        if let Some(last) = self.ranges.last_mut()
            && end > last.1
        {
            last.1 = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_with_tolerance() {
        let r = TimeRanges::from_unsorted(vec![(2.0, 3.0), (0.0, 1.0), (1.01, 2.0), (5.0, 6.0)], 0.02);
        assert_eq!(r.as_slice(), &[(0.0, 3.0), (5.0, 6.0)]);
        assert!(r.contains(2.5));
        assert!(!r.contains(4.0));
        assert_eq!(r.highest_end(), Some(6.0));
    }

    #[test]
    fn intersects_tracks() {
        let video = TimeRanges::from_unsorted(vec![(0.0, 4.0), (6.0, 10.0)], 0.0);
        let audio = TimeRanges::from_unsorted(vec![(0.0, 8.0)], 0.0);
        assert_eq!(video.intersect(&audio).as_slice(), &[(0.0, 4.0), (6.0, 8.0)]);
        assert_eq!(video.union(&audio).as_slice(), &[(0.0, 10.0)]);
    }
}
