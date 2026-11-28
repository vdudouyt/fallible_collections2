//! Tests ported from `alloc/src/collections/btree/node/tests.rs` (Rust 1.99.0).

use super::*;
use crate::alloc::Alloc;

#[test]
fn test_splitpoint() {
    for idx in 0..=CAPACITY {
        let (middle_kv_idx, insertion) = splitpoint(idx);

        // Simulate performing the split:
        let mut left_len = middle_kv_idx;
        let mut right_len = CAPACITY - middle_kv_idx - 1;
        match insertion {
            LeftOrRight::Left(edge_idx) => {
                assert!(edge_idx <= left_len);
                left_len += 1;
            }
            LeftOrRight::Right(edge_idx) => {
                assert!(edge_idx <= right_len);
                right_len += 1;
            }
        }
        assert!(left_len >= MIN_LEN_AFTER_SPLIT);
        assert!(right_len >= MIN_LEN_AFTER_SPLIT);
        assert!(left_len + right_len == CAPACITY);
    }
}

#[test]
fn test_partial_eq() {
    let alloc = Alloc::SYSTEM;
    let mut root1 = NodeRef::new_leaf(alloc).unwrap();
    root1.borrow_mut().push(1, ());
    let mut root1: Root<_, _> = root1.forget_type();
    root1.push_internal_level(alloc).unwrap();
    let root2 = Root::new(alloc).unwrap();
    root1.reborrow().assert_back_pointers();
    root2.reborrow().assert_back_pointers();

    let leaf_edge_1a = root1.reborrow().first_leaf_edge().forget_node_type();
    let leaf_edge_1b = root1.reborrow().last_leaf_edge().forget_node_type();
    let top_edge_1 = root1.reborrow().first_edge();
    let top_edge_2 = root2.reborrow().first_edge();

    assert!(leaf_edge_1a == leaf_edge_1a);
    assert!(leaf_edge_1a != leaf_edge_1b);
    assert!(leaf_edge_1a != top_edge_1);
    assert!(leaf_edge_1a != top_edge_2);
    assert!(top_edge_1 == top_edge_1);
    assert!(top_edge_1 != top_edge_2);

    root1.pop_internal_level(alloc);
    unsafe { root1.into_dying().deallocate_and_ascend(alloc) };
    unsafe { root2.into_dying().deallocate_and_ascend(alloc) };
}

#[test]
#[cfg(target_arch = "x86_64")]
#[cfg_attr(miri, ignore)]
fn test_sizes() {
    assert_eq!(size_of::<LeafNode<(), ()>>(), 16);
    assert_eq!(size_of::<LeafNode<i64, i64>>(), 16 + CAPACITY * 2 * 8);
    assert_eq!(size_of::<InternalNode<(), ()>>(), 16 + (CAPACITY + 1) * 8);
    assert_eq!(
        size_of::<InternalNode<i64, i64>>(),
        16 + (CAPACITY * 3 + 1) * 8
    );
}
