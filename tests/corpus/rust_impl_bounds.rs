#![no_std]
#[repr(C)]
pub struct Word(pub u32);
trait A {
    fn read(&self) -> u32;
}
trait B {
    fn read(&self) -> u32;
}
impl A for Word {
    fn read(&self) -> u32 {
        self.0 + 1
    }
}
impl B for Word {
    fn read(&self) -> u32 {
        self.0 + 2
    }
}
impl Word {
    fn read(&self) -> u32 {
        self.0 + 4
    }
}
#[repr(C)]
pub struct Pair<X, Y> {
    left: X,
    right: Y,
}
impl<L: A, R: B> Pair<L, R> {
    fn sum(&self) -> u32 {
        self.left.read() + self.right.read()
    }
    fn alias(&self) -> u32 {
        let p = &self.left;
        let q = &self.right;
        p.read() ^ q.read()
    }
    fn qualified(&self) -> u32 {
        L::read(&self.left) ^ <R as B>::read(&self.right)
    }
    fn direct(x: &L, y: &R) -> u32 {
        x.read() ^ y.read()
    }
}
fn local<X: A, Y: B>(x: &X, y: &Y) -> u32 {
    let p = x;
    let z = p;
    let q = y;
    z.read() ^ q.read()
}
#[unsafe(no_mangle)]
pub fn sum(x: &Pair<Word, Word>) -> u32 {
    x.sum()
}
#[unsafe(no_mangle)]
pub fn alias(x: &Pair<Word, Word>) -> u32 {
    x.alias()
}
#[unsafe(no_mangle)]
pub fn qualified(x: &Pair<Word, Word>) -> u32 {
    x.qualified()
}
#[unsafe(no_mangle)]
pub fn direct(x: &Word, y: &Word) -> u32 {
    Pair::<Word, Word>::direct(x, y)
}
#[unsafe(no_mangle)]
pub fn local_alias(x: &Word, y: &Word) -> u32 {
    local(x, y)
}

#[unsafe(no_mangle)]
pub fn concrete_inherent(x: &Word) -> u32 {
    x.read()
}

impl<V: A> Pair<V, V> {
    fn repeated(&self) -> u32 {
        self.left.read() ^ self.right.read()
    }
}
type Reverse<P, Q> = Pair<Q, P>;
impl<P: A, Q: B> Reverse<P, Q> {
    fn reordered(&self) -> u32 {
        self.left.read() ^ self.right.read()
    }
}

#[unsafe(no_mangle)]
pub fn repeated(x: &Pair<Word, Word>) -> u32 {
    x.repeated()
}
#[unsafe(no_mangle)]
pub fn reordered(x: &Pair<Word, Word>) -> u32 {
    x.reordered()
}

#[repr(C)]
pub struct Holder<T>(pub T);

trait Reading: A {
    type Out;
    const EXTRA: u32;
    fn convert(&self) -> Self::Out;
}
impl Reading for Word {
    type Out = u32;
    const EXTRA: u32 = 3;
    fn convert(&self) -> u32 {
        self.0 + 6
    }
}
impl Word {
    const EXTRA: u32 = 5;
    fn convert(&self) -> u32 {
        self.0 + 90
    }
}
impl<P> Holder<P>
where
    P: Reading<Out = u32>,
{
    fn value(&self) -> P::Out {
        self.0.read() + P::EXTRA
    }
    fn delegated(&self) -> P::Out {
        self.value()
    }
    fn path(&self) -> P::Out {
        Reading::convert(&self.0)
    }
}
impl<U> Holder<U> {
    fn on_method(&self) -> u32
    where
        U: Reading<Out = u32>,
    {
        self.0.convert() ^ U::EXTRA
    }
}
trait Source {
    fn get(&self) -> u32;
}
impl<R: Reading<Out = u32>> Source for Holder<R> {
    fn get(&self) -> u32 {
        let value = &self.0;
        value.read() + R::EXTRA
    }
}
trait Update {
    fn step(&mut self);
}
impl Update for Word {
    fn step(&mut self) {
        self.0 += 7;
    }
}
impl Word {
    pub fn step(&mut self) {
        self.0 += 13;
    }
}
impl<X: Update> Holder<X> {
    fn advance(&mut self) {
        let r = &mut self.0;
        r.step();
    }
}

#[unsafe(no_mangle)]
pub fn via_where(x: &Holder<Word>) -> u32 {
    x.value()
}
#[unsafe(no_mangle)]
pub fn delegated(x: &Holder<Word>) -> u32 {
    x.delegated()
}
#[unsafe(no_mangle)]
pub fn via_trait(x: &Holder<Word>) -> u32 {
    x.get()
}
#[unsafe(no_mangle)]
pub fn via_path(x: &Holder<Word>) -> u32 {
    x.path()
}
#[unsafe(no_mangle)]
pub fn method_only(x: &Holder<Word>) -> u32 {
    x.on_method()
}
#[unsafe(no_mangle)]
pub fn mutable(x: &mut Holder<Word>) {
    x.advance();
}

trait Generic<Item> {
    fn lookup(&self) -> Item;
}
impl Generic<u32> for Word {
    fn lookup(&self) -> u32 {
        self.0 + 10
    }
}
impl Generic<usize> for Word {
    fn lookup(&self) -> usize {
        self.0 as usize + 20
    }
}
impl<P: Generic<usize>> Holder<P> {
    fn selected(&self) -> usize {
        Generic::lookup(&self.0)
    }
}
#[unsafe(no_mangle)]
pub fn by_argument(x: &Holder<Word>) -> usize {
    x.selected()
}

impl<X: A + B> Holder<X> {
    fn disambiguated(&self) -> u32 {
        <X as A>::read(&self.0) + <X as B>::read(&self.0)
    }
}
#[unsafe(no_mangle)]
pub fn both_bounds(x: &Holder<Word>) -> u32 {
    x.disambiguated()
}

trait Action<P: A> {
    fn act(&self, input: &P) -> u32 {
        let alias = input;
        alias.read()
    }
}
#[repr(C)]
pub struct Device(u32);
impl Action<Word> for Device {}
#[unsafe(no_mangle)]
pub fn in_default(d: &Device, x: &Word) -> u32 {
    d.act(x)
}

mod imported {
    use super::{A as Access, Word};
    #[repr(C)]
    pub struct Slot<T> {
        pub inner: T,
    }
    impl<T: Access> Slot<T> {
        fn load(&self) -> u32 {
            let val = &self.inner;
            let val = &*val;
            val.read()
        }
    }
    #[unsafe(no_mangle)]
    pub fn imported_bound(x: &Slot<Word>) -> u32 {
        x.load()
    }
}
