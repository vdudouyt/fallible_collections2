#![no_main]

use fallible_collections2::{Alloc, BTreeMap, HashMap, HashSet, Vec as FVec, VecDeque};
use libfuzzer_sys::fuzz_target;

fn take_u16(data: &[u8], pos: &mut usize) -> u16 {
    let hi = data[*pos % data.len()] as u16;
    *pos += 1;
    let lo = data[*pos % data.len()] as u16;
    *pos += 1;
    (hi << 8) | lo
}

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    let mut vec: FVec<u16> = FVec::new_in(Alloc::SYSTEM);
    let mut deque: VecDeque<u16> = VecDeque::new_in(Alloc::SYSTEM);
    let mut btree: BTreeMap<u16, u16> = BTreeMap::new_in(Alloc::SYSTEM);
    let mut hash: HashMap<u16, u16> = HashMap::new_in(Alloc::SYSTEM);
    let mut set: HashSet<u16> = HashSet::new_in(Alloc::SYSTEM);

    let mut pos = 0usize;
    let ops = data.len().min(4096);
    for _ in 0..ops {
        let op = data[pos % data.len()] % 12;
        pos += 1;
        let arg = take_u16(data, &mut pos);
        let val = arg.wrapping_mul(31);

        match op {
            0 => {
                vec.push(val).unwrap();
                deque.push_back(val).unwrap();
                btree.insert(val, val).unwrap();
                hash.insert(val, val).unwrap();
                set.insert(val).unwrap();
            }
            1 => {
                vec.pop();
                deque.pop_front();
                deque.pop_back();
                let _ = btree.remove(&val);
                let _ = hash.remove(&val);
                let _ = set.remove(&val);
            }
            2 => {
                let idx = (arg as usize) % (vec.len() + 1);
                vec.insert(idx, val).unwrap();
                let idx = (arg as usize) % (deque.len() + 1);
                deque.insert(idx, val).unwrap();
            }
            3 => {
                if !vec.is_empty() {
                    let idx = (arg as usize) % vec.len();
                    let _ = vec.remove(idx);
                }
                if !deque.is_empty() {
                    let idx = (arg as usize) % deque.len();
                    let _ = deque.remove(idx);
                }
            }
            4 => {
                if !vec.is_empty() {
                    let idx = (arg as usize) % vec.len();
                    let _ = vec.swap_remove(idx);
                }
                if !deque.is_empty() {
                    let idx = (arg as usize) % deque.len();
                    let _ = deque.swap_remove_front(idx);
                }
            }
            5 => {
                let n = (arg as usize) % (vec.len() + 1);
                vec.truncate(n);
                let n = (arg as usize) % (deque.len() + 1);
                deque.truncate(n);
            }
            6 => {
                vec.reserve((arg as usize) % 64).unwrap();
                deque.reserve((arg as usize) % 64).unwrap();
                hash.reserve((arg as usize) % 64).unwrap();
                set.reserve((arg as usize) % 64).unwrap();
            }
            7 => {
                if !vec.is_empty() {
                    let start = (arg as usize) % (vec.len() + 1);
                    let end = start + ((val as usize) % (vec.len() - start + 1));
                    let drained = vec.drain(start..end).unwrap().count();
                    assert_eq!(drained, end - start);
                }
                if !deque.is_empty() {
                    let start = (arg as usize) % (deque.len() + 1);
                    let end = start + ((val as usize) % (deque.len() - start + 1));
                    let drained = deque.drain(start..end).unwrap().count();
                    assert_eq!(drained, end - start);
                }
            }
            8 => {
                let extra = [val, val.wrapping_add(1), val.wrapping_add(2)];
                vec.extend_from_slice(&extra).unwrap();
                deque.extend(extra.iter().copied()).unwrap();
            }
            9 => {
                let idx = (arg as usize) % (vec.len() + 1);
                let _ = vec.split_off(idx);
                let idx = (arg as usize) % (deque.len() + 1);
                let _ = deque.split_off(idx);
            }
            10 => {
                let _ = vec.get((arg as usize) % vec.len().max(1));
                let _ = deque.get((arg as usize) % deque.len().max(1));
                let _ = btree.get(&val);
                let _ = hash.get(&val);
                let _ = set.contains(&val);
            }
            11 => {
                // Exercise the entry APIs with the same key.
                let entry = btree.entry(val);
                entry.or_insert(val).unwrap();
                let entry = hash.entry(val).unwrap();
                entry.or_insert(val);
                let _ = set.entry(val).unwrap();
            }
            _ => unreachable!(),
        }

        // Invariants that should hold for every operation sequence.
        assert!(vec.len() <= vec.capacity());
        assert!(deque.len() <= deque.capacity());
        assert_eq!(vec.iter().count(), vec.len());
        assert_eq!(deque.iter().count(), deque.len());
    }
});
